import { createHash } from "node:crypto";
import { resolveToken, type AuthOptions } from "./auth";
import { nodeFetch, requestHeaders } from "./version";
import { a2aBinding, holdsUnsafeInteger, type ClientSigner } from "./client_sig";
import { parseLossless, readJson } from "./json";

/**
 * A presented mandate (Boundary H, A1 at the gateway): a grant signed by its establishing authority,
 * and the holder's base64 possession proof. Sent as `params._meta.mandate`; a gateway with an
 * execution authority establishes it for the call. {@link ClientSigner.provePossession} makes one for a grant a client
 * holds; {@link mandateRequestBytes} is exactly what the holder signs.
 */
export interface PresentedMandate {
  grant: unknown;
  possession: string;
}

/** Options for {@link A2aClient.send} and {@link A2aClient.stream}. */
export interface SendOptions {
  mandate?: PresentedMandate;
  /**
   * The run this call belongs to — one key segment, sent as `params._meta.correlation` and carried onto every
   * evidence record the gateway writes for it (adopter-surface X4).
   */
  correlation?: string;
  /**
   * The content hash (64 lowercase hex) of the record this call depends on, sent as `params._meta.parent`. The
   * gateway refuses a malformed value (`request_malformed`).
   */
  parent?: string;
}

/**
 * `value` as `JSON.stringify` would send it, with members in `order` and no whitespace — and nothing it would leave
 * out: an `undefined`, function or symbol member is dropped, and is `null` inside an array; `toJSON` is honoured. So a
 * digest is of the body the gateway receives (#744's review, round 2). `undefined` for a value that sends nothing.
 */
function serialise(value: unknown, order: (a: string, b: string) => number): string | undefined {
  if (value !== null && typeof value === "object" && typeof (value as { toJSON?: unknown }).toJSON === "function") {
    value = (value as { toJSON: () => unknown }).toJSON();
  }
  if (value === undefined || typeof value === "function" || typeof value === "symbol") return undefined;
  if (Array.isArray(value)) return `[${value.map((v) => serialise(v, order) ?? "null").join(",")}]`;
  if (value !== null && typeof value === "object") {
    const obj = value as Record<string, unknown>;
    const members = Object.keys(obj)
      .map((k) => [k, serialise(obj[k], order)] as const)
      .filter((m): m is readonly [string, string] => m[1] !== undefined)
      .sort((a, b) => order(a[0], b[0]));
    return `{${members.map(([k, v]) => `${JSON.stringify(k)}:${v}`).join(",")}}`;
  }
  return JSON.stringify(value);
}

/** UTF-16 code-unit order — RFC 8785's. */
function utf16Order(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** RFC 8785 (JCS): members by UTF-16 code units, ECMAScript number and string forms; a body that sends nothing is `null`. */
function canonicalJson(value: unknown): string {
  return serialise(value, utf16Order) ?? "null";
}

/**
 * SHA-256 of `args` in RFC 8785 (JCS) form: members sorted by UTF-16 code units, ECMAScript number and string forms,
 * no whitespace, and only what `JSON.stringify` sends (an `undefined`, function or symbol member dropped, `null` in an
 * array, `toJSON` honoured), so the digest is of the body the gateway receives. This is the digest a **client
 * signature** (`cs`) binds ({@link mcpBinding}); for `/a2a` the arguments are `{ text: message }`. A possession proof
 * binds the same digest since identity-and-lifecycle I3 ({@link mandateArgumentsDigest}, which also refuses an unsafe
 * integer).
 */
export function argumentsDigest(args: unknown): Uint8Array {
  return new Uint8Array(createHash("sha256").update(canonicalJson(args), "utf8").digest());
}

/**
 * SHA-256 of `args` as the gateway digests a mandate's arguments (`gateway_authority::arguments_digest`): the digest a
 * **possession proof** binds ({@link mandateRequestBytes}) and a grant's `bound:args:`. Since identity-and-lifecycle
 * I3 (§9 O1) it is RFC 8785 — the same as {@link argumentsDigest} — so a float in exponent form binds in every
 * language. Throws for arguments holding an integer outside ±(2^53 − 1), which no digest binds exactly: send it as a
 * string. Pinned by the `digest_cases` of `tests/fixtures/possession/vector.json`.
 */
export function mandateArgumentsDigest(args: unknown): Uint8Array {
  if (holdsUnsafeInteger(args)) {
    throw new Error("an integer outside ±(2^53 - 1) cannot be bound exactly by a mandate: send it as a string");
  }
  return argumentsDigest(args);
}

/**
 * The exact request bytes a presented mandate's possession proof binds to. Only the part of
 * `resource` before `@` is bound. Pinned by a golden vector shared with the gateway and the Python SDK.
 */
export function mandateRequestBytes(operation: string, resource: string, digest: Uint8Array): Uint8Array {
  if (digest.length !== 32) throw new Error("the arguments digest is 32 bytes");
  const enc = new TextEncoder();
  const parts = [enc.encode(operation), enc.encode(resource.split("@")[0])];
  const chunks: Uint8Array[] = [enc.encode("mycelium.gateway/mandate-request/1")];
  for (const p of parts) {
    const len = new Uint8Array(4);
    new DataView(len.buffer).setUint32(0, p.length, true);
    chunks.push(len, p);
  }
  chunks.push(digest);
  const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0));
  let off = 0;
  for (const c of chunks) { out.set(c, off); off += c.length; }
  return out;
}

/**
 * @internal The `params` of a task request, with `_meta.mandate` when one is presented and the client's own
 * signature (`_meta.cs`/`cn`, over the skill and `{text: message}`) when a signer is given.
 */
export function taskParams(taskId: string, skillId: string, message: string, opts?: SendOptions, signer?: ClientSigner): Record<string, unknown> {
  const params: Record<string, unknown> = {
    id:      taskId,
    skillId,
    message: { role: "user", parts: [{ type: "text", text: message }] },
  };
  const meta: Record<string, unknown> = {};
  if (opts?.mandate) meta.mandate = opts.mandate;
  if (opts?.correlation !== undefined) meta.correlation = opts.correlation;
  if (opts?.parent !== undefined) meta.parent = opts.parent;
  if (signer) Object.assign(meta, signer.sign(...a2aBinding(skillId, message)));
  if (Object.keys(meta).length > 0) params._meta = meta;
  return params;
}
/**
 * A2A (Agent-to-Agent) protocol client for Mycelium.
 *
 * Lets TypeScript callers discover and invoke skills on A2A-protocol nodes
 * (requires the `a2a` cargo feature on the server side).
 *
 * @example
 * ```typescript
 * const client = new A2aClient("http://localhost:8300");
 * const card   = await client.fetchCard();
 * const reply  = await client.send("compute/gpu", "hello");
 * for await (const event of client.stream("compute/gpu", "hello")) {
 *   console.log(event.status?.state);
 * }
 * ```
 */

// ── Refusals ───────────────────────────────────────────────────────────────

/** A JSON-RPC error from the A2A endpoint, with the code kept as a number. */
export class A2aError extends Error {
  constructor(
    readonly code: number,
    readonly detail: string,
    readonly data: Record<string, unknown> = {},
  ) {
    super(`A2A error ${code}: ${detail}`);
    this.name = "A2aError";
  }

  /**
   * The machine-readable reason, `data.reason`, where the gateway gave one. `cancel_not_standing` after {@link A2aClient.cancel}:
   * the cancel is made and its record is written over by another member; the task is kept, cancel it again. `cancelled`: the call
   * was withdrawn while it ran.
   */
  get reason(): string | undefined {
    return this.data.reason as string | undefined;
  }

  /**
   * Why the provider did not take the call's own mandate, `data.cause`: `revoked`, `barred` (it may have been cancelled, and did
   * not run), `expired` and others.
   */
  get mandateCause(): string | undefined {
    return this.data.cause as string | undefined;
  }
}

/**
 * The gateway's action evaluator refused the call.
 *
 * **Three refusals, and they must not be collapsed.** This is the distinction the whole
 * authorisation slice exists to keep, and it has to survive the trip to a caller:
 *
 * - `action_denied` (-32030) — an authority decided **no**: a prohibition matched, or the mandate presented does not
 *   admit the call. Do not retry; the answer will not change until the policy or the mandate does. `mandateRevoked` names
 *   the one case to ask anew for.
 * - `authority_not_established` (-32031) — **nobody decided**. No clause covered the action, a
 *   fact could not be established, the policy revision was not the expected one, or the operation
 *   is outside the reviewed catalogue. This is *not* evidence of drift: treating it as a violation
 *   reports a breach that never happened.
 * - `evidence_not_recorded` (-32032) — the policy **permitted** it, but the decision could not be
 *   recorded, so it was refused anyway. An action allowed to proceed with no record of why is an
 *   unlogged gate, not governance.
 *
 * `policyRevision` is what tells a *stale policy* apart from a real denial: if the refusal names a
 * revision you did not deploy, redeploy and retry rather than stop.
 */
export class ActionRefusedError extends A2aError {
  static readonly DENIED = "action_denied";
  static readonly NOT_ESTABLISHED = "authority_not_established";
  static readonly NOT_RECORDED = "evidence_not_recorded";

  /** The three JSON-RPC codes the evaluator seam uses. */
  static readonly CODES: Record<number, string> = {
    [-32030]: ActionRefusedError.DENIED,
    [-32031]: ActionRefusedError.NOT_ESTABLISHED,
    [-32032]: ActionRefusedError.NOT_RECORDED,
  };

  constructor(code: number, detail: string, data: Record<string, unknown> = {}) {
    super(code, detail, data);
    this.name = "ActionRefusedError";
  }

  /** The machine-readable reason, from `data.reason` or the code. */
  get reason(): string {
    return (this.data.reason as string) ?? ActionRefusedError.CODES[this.code] ?? "unknown";
  }

  /** An authority decided no. */
  get denied(): boolean {
    return this.reason === ActionRefusedError.DENIED;
  }

  /** The mandate or grant presented is revoked and will never be admitted again: send the call without it, or with a new one. */
  get mandateRevoked(): boolean {
    return this.data.detail === "mandate_revoked";
  }

  /** Nobody decided — **never** the same as a denial. */
  get authorityNotEstablished(): boolean {
    return this.reason === ActionRefusedError.NOT_ESTABLISHED;
  }

  /** Permitted, but unrecordable, so refused. */
  get evidenceNotRecorded(): boolean {
    return this.reason === ActionRefusedError.NOT_RECORDED;
  }

  /** Which policy artifact decided, when the gateway said. */
  get policyRevision(): string | undefined {
    return this.data.policy_revision as string | undefined;
  }

  /** What the evaluator reports it checked. */
  get checked(): string[] {
    return (this.data.checked as string[]) ?? [];
  }
}

/**
 * The task was cancelled (engineering review ER26): its send was answered `status.state` `"canceled"` — a cancel
 * recorded at the gateway won — so there is no result. Distinct from an empty answer, which `send` returns as `""`.
 * Not a JSON-RPC error: `code` is `0`, and `taskId` names the task.
 */
export class TaskCanceledError extends A2aError {
  constructor(readonly taskId: string) {
    super(0, `the task ${taskId} was cancelled; it has no result`, { task_id: taskId });
    this.name = "TaskCanceledError";
  }
}

/** Throw the most specific error type this JSON-RPC error warrants. */
export function raiseForError(error: {
  code: number;
  message: string;
  data?: Record<string, unknown>;
}): never {
  if (error.code in ActionRefusedError.CODES) {
    throw new ActionRefusedError(error.code, error.message, error.data ?? {});
  }
  throw new A2aError(error.code, error.message, error.data ?? {});
}

// ── Wire types ─────────────────────────────────────────────────────────────

export interface AgentCard {
  name:         string;
  url:          string;
  version:      string;
  capabilities: A2aCapabilities;
  skills:       AgentSkill[];
}

export interface A2aCapabilities {
  streaming: boolean;
}

export interface AgentSkill {
  id:          string;
  name:        string;
  description: string;
}

export interface Task {
  id:        string;
  status:    TaskStatus;
  artifacts?: Artifact[];
}

export interface TaskStatus {
  state: "submitted" | "working" | "completed" | "failed" | "canceled";
}

export interface Artifact {
  parts: Part[];
}

export type Part = { type: "text"; text: string };

export interface TaskStatusUpdate {
  id:     string;
  /**
   * Absent on one event only: a cancel of the task was not recorded, or its outcome is not known at the gateway
   * (`error` `"cancel_not_recorded"`), so no state is claimed; that event ends the stream.
   */
  status?: TaskStatus;
  /** Present when state is "completed". */
  artifacts?: Artifact[];
  error?: string;
  detail?: string;
}

// ── Client ─────────────────────────────────────────────────────────────────

/**
 * HTTP client for A2A-protocol Mycelium nodes.
 *
 * All methods use the standard `fetch` API — no runtime-specific dependencies.
 */
export class A2aClient {
  private readonly baseUrl: string;
  private readonly auth: Record<string, string>;
  private readonly timeoutMs: number;
  /**
   * A service's {@link ClientSigner} (identity-and-lifecycle I1): every `send` and `stream` is then signed with its
   * client-certificate key (`params._meta.cs`/`cn`), and the provider checks it. Its principal must be the one the
   * bearer authenticates as.
   */
  readonly signer?: ClientSigner;

  // A full URL is taken here, so the scheme is in it; only the bearer applies.
  constructor(agentCardUrl: string, { timeoutMs = 30_000, token, signer }: { timeoutMs?: number; signer?: ClientSigner } & Pick<AuthOptions, "token"> = {}) {
    this.baseUrl   = agentCardUrl.replace(/\/$/, "");
    this.timeoutMs = timeoutMs;
    this.auth      = requestHeaders(resolveToken(token));
    this.signer    = signer;
  }

  // ── Discovery ───────────────────────────────────────────────────────────

  /** Fetch the AgentCard from `/.well-known/agent.json`. */
  async fetchCard(): Promise<AgentCard> {
    const resp = await nodeFetch(this.baseUrl, "/.well-known/agent.json", {
      headers: this.auth,
      signal: AbortSignal.timeout(this.timeoutMs),
    });
    if (!resp.ok) throw new Error(`AgentCard fetch failed: ${resp.status}`);
    return (await readJson(resp)) as AgentCard;
  }

  // ── Synchronous dispatch ────────────────────────────────────────────────

  /**
   * Send a `tasks/send` request and return the reply text.
   *
   * @param skillId  Skill ID in `"ns/name"` format, e.g. `"compute/gpu"`.
   * @param message  Plain-text input to the skill.
   * @returns First text part of the completed task's first artifact.
   * @throws {TaskCanceledError} When the task was cancelled (its send is answered `canceled`).
   * @throws {Error} On JSON-RPC error or HTTP failure.
   */
  async send(skillId: string, message: string, opts?: SendOptions): Promise<string> {
    const taskId  = crypto.randomUUID();
    const payload = {
      jsonrpc: "2.0",
      id:      1,
      method:  "tasks/send",
      params:  taskParams(taskId, skillId, message, opts, this.signer),
    };

    const resp = await nodeFetch(this.baseUrl, "/a2a", {
      method:  "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      body:    JSON.stringify(payload),
      signal:  AbortSignal.timeout(this.timeoutMs + 5_000),
    });
    if (!resp.ok) throw new Error(`/a2a responded ${resp.status}`);

    const body = (await readJson(resp)) as {
      result?: Task;
      error?: { code: number; message: string; data?: Record<string, unknown> };
    };
    if (body.error) {
      raiseForError(body.error);
    }
    const task = body.result ?? { id: taskId, status: { state: "failed" } };
    if (task.status?.state === "canceled") throw new TaskCanceledError(task.id ?? taskId);
    return extractText(task);
  }

  // ── Task lifecycle ──────────────────────────────────────────────────────

  /**
   * `tasks/get`: the task as the node holds it. Readable only by the identity that created it; another bearer is
   * answered with a JSON-RPC error. A task lives in the node that accepted it: after that node restarts, or at
   * another node, the id is unknown.
   */
  async getTask(taskId: string): Promise<Task> {
    return this.taskCall("tasks/get", taskId);
  }

  /**
   * `tasks/cancel`: ask the node to cancel a task this bearer created, and return the task as it stands
   * (`status.state` is `"canceled"` when the node took the cancel). A task already `completed` or `failed` is
   * answered with a JSON-RPC error: a terminal task is not re-opened. This is the one cancel this SDK carries:
   * `tools/call` has none, and ending a stream closes only the client's side (adopter-surface X7).
   */
  async cancel(taskId: string): Promise<Task> {
    return this.taskCall("tasks/cancel", taskId);
  }

  private async taskCall(method: "tasks/get" | "tasks/cancel", taskId: string): Promise<Task> {
    const resp = await nodeFetch(this.baseUrl, "/a2a", {
      method:  "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      body:    JSON.stringify({ jsonrpc: "2.0", id: 1, method, params: { id: taskId } }),
      signal:  AbortSignal.timeout(this.timeoutMs + 5_000),
    });
    if (!resp.ok) throw new Error(`/a2a responded ${resp.status}`);
    const body = (await readJson(resp)) as {
      result?: Task;
      error?: { code: number; message: string; data?: Record<string, unknown> };
    };
    if (body.error) {
      raiseForError(body.error);
    }
    return body.result ?? { id: taskId, status: { state: "failed" } };
  }

  // ── SSE streaming ────────────────────────────────────────────────────────

  /**
   * Send a `tasks/sendSubscribe` request and yield status events until the
   * task reaches a terminal state (`completed`, `failed`, or `canceled`), or an event with no `status` — a cancel
   * not recorded, or whose outcome the gateway does not know (`error` `"cancel_not_recorded"`); the task is kept.
   *
   * @param skillId  Skill ID in `"ns/name"` format.
   * @param message  Plain-text input.
   */
  async *stream(skillId: string, message: string, opts?: SendOptions): AsyncGenerator<TaskStatusUpdate> {
    const taskId  = crypto.randomUUID();
    const payload = {
      jsonrpc: "2.0",
      id:      1,
      method:  "tasks/sendSubscribe",
      params:  taskParams(taskId, skillId, message, opts, this.signer),
    };

    const resp = await nodeFetch(this.baseUrl, "/a2a", {
      method:  "POST",
      headers: { "Content-Type": "application/json", ...this.auth },
      body:    JSON.stringify(payload),
      signal:  AbortSignal.timeout(this.timeoutMs + 5_000),
    });
    if (!resp.ok) throw new Error(`/a2a SSE responded ${resp.status}`);
    if (!resp.body) throw new Error("/a2a SSE response has no body");

    const reader  = resp.body.getReader();
    const decoder = new TextDecoder();
    let   buffer  = "";

    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        const lines = buffer.split("\n");
        buffer = lines.pop() ?? "";
        for (const line of lines) {
          if (line.startsWith("data:")) {
            const data = line.slice(5).trim();
            if (!data) continue;
            let event: TaskStatusUpdate;
            try {
              event = parseLossless(data) as TaskStatusUpdate;
            } catch {
              continue; // ignore malformed SSE data
            }
            yield event;
            const state = event.status?.state;
            if (state === undefined || state === "completed" || state === "failed" || state === "canceled") return;
          }
        }
      }
    } finally {
      reader.cancel().catch(() => undefined);
    }
  }
}

// ── Helpers ────────────────────────────────────────────────────────────────

function extractText(task: Task): string {
  const artifacts = task.artifacts ?? [];
  if (!artifacts.length) return "";
  const parts = artifacts[0].parts ?? [];
  if (!parts.length) return "";
  const part = parts[0];
  return part.type === "text" ? part.text : "";
}
