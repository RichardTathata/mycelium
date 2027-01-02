import { sseStream } from "./sse";
import { parseLossless, readJson, stringifyLossless, toBigInt } from "./json";
import { Federation } from "./federation";
import { Artifacts } from "./artifacts";
import { baseUrl, resolveToken, type AuthOptions } from "./auth";
import { nodeFetch, requestHeaders } from "./version";
import { pathSegment, wholeSeconds, withCausal } from "./wire";
import { shownFromRecord, type ClientSigner, type Shown, type SignedMandateGrant } from "./client_sig";
import {
  KvReceipt,
  CausalOptions,
  CapabilityHandle,
  UnitHandle,
  DemandStatus,
  Leadership,
  LockGuard,
  LogEntry,
  MailboxEvent,
  RpcRequest,
  ScheduleDeclaration,
  ScheduleLast,
  ScheduleRun,
  Signal,
  ToolCall,
  CommitResult,
} from "./types";

/** The node's bound on a re-assertion or lease period (`MAX_TIMER_PERIOD_SECS`): past it the gateway answers 400 `timer_out_of_range`. */
export const MAX_TIMER_PERIOD_SECS = 3600;

/** Whole seconds, rounded up; refused locally at 0 or past the node's 3600 s bound, as the node refuses them (post-360 row E). */
function timerPeriod(secs: number, name: string): number {
  if (secs === 0) {
    throw new Error(`${name} must be at least 1 second (the node refuses 0), not 0`);
  }
  const whole = wholeSeconds(secs, 1, name);
  if (whole > MAX_TIMER_PERIOD_SECS) {
    throw new Error(`${name} ${String(secs)} is past the node's bound of ${MAX_TIMER_PERIOD_SECS} seconds`);
  }
  return whole;
}

function b64(buf: Buffer | Uint8Array): string {
  return Buffer.from(buf).toString("base64");
}

function fromb64(s: string): Buffer {
  return Buffer.from(s, "base64");
}

/**
 * Reads the gateway's `"local_durability"`, `"local_durability_error"` and `"local_durability_detail"` (absent on a pre-v2.8.0 node → `null`).
 */
function commitResult(data: {
  local_durability?: string;
  local_durability_error?: string;
  local_durability_detail?: string;
}): CommitResult {
  return {
    localDurability: typeof data.local_durability === "string" ? data.local_durability : null,
    localDurabilityError:
      typeof data.local_durability_error === "string" ? data.local_durability_error : null,
    localDurabilityDetail:
      typeof data.local_durability_detail === "string" ? data.local_durability_detail : null,
  };
}

/**
 * Connects to a running Rust Mycelium node over loopback HTTP.
 *
 * No native extension — the HTTP gateway sidecar adds ~1 ms per call,
 * invisible next to LLM inference latency.
 */
/**
 * The gateway refused a **protected** RPC kind on a raw mesh route (HTTP 403 `protected_kind`).
 * `mcp.invoke`, `skill.invoke` and `llm.invoke` (plus any kind the operator lists in
 * `protected_rpc_kinds`) are work with a door of their own, where authority is checked: use `/mcp`,
 * `A2aClient` or the LLM client instead.
 */

export class ProtectedKindError extends Error {
  constructor(public readonly kind: string, message: string) {
    super(message);
    this.name = "ProtectedKindError";
  }
}

/**
 * A serve stream (`rpcServe`) was **closed by the node** because a receiver of its own registered for the kind:
 * the node now serves it, so no client stream may hold it (0.2.6; substrate post-360 row R). A
 * `ProtectedKindError`, so a handler for the refusal at open catches this too.
 */
/**
 * `rpcConfirmStopped` was called for a request whose stream never received a `cancel` event for it
 * (identity-and-lifecycle I4; the maintainer's decision of 2026-11-17): the SDK never claims a stop it was not asked
 * for. Thrown before anything is sent.
 */
export class CancelNotReceivedError extends Error {
  constructor(public readonly nonceHex: string) {
    super(`no cancel event was received for request ${nonceHex} on its stream; a stop is confirmed only when asked`);
    this.name = "CancelNotReceivedError";
  }
}

export class ServeEvictedError extends ProtectedKindError {
  constructor(kind: string, message: string) {
    super(kind, message);
    this.name = "ServeEvictedError";
  }
}

/**
 * The gateway refused a schedule run stream (adopter-surface Y12): the declaration is not one valid `[[schedule]]`
 * (`status` 400 or 422, `detail` naming what), or this node already runs the id (`status` 409, `schedule_running`).
 */
export class ScheduleRefusedError extends Error {
  constructor(public readonly status: number, public readonly error: string, public readonly detail: string) {
    super(`schedule refused (${status} ${error}): ${detail}`);
    this.name = "ScheduleRefusedError";
  }
}

/**
 * `scheduleAck` was refused (HTTP 403 `unserved_run`): the run was not handed to this principal, was answered
 * already, or ended without an answer — past its period, or after the stream closed — and nothing was recorded.
 */
export class UnservedRunError extends Error {
  readonly status = 403;
  constructor(public readonly runId: string, message: string) {
    super(message);
    this.name = "UnservedRunError";
  }
}

/**
 * The gateway refused to provide a tool (`serveTool`, #974): `status` 400 (`invalid_request`, `invalid_tool_name`,
 * `invalid_schema`, `description_conflict`), 409 (`tool_name_held`), 413 (`request_too_large`), 429
 * (`too_many_provided_tools`) or 503 (`not_registered`); `error` names which, `detail` says why. Nothing was
 * registered.
 */
export class ToolProvideRefusedError extends Error {
  /** True for a refusal that passes with time: `tool_name_settling` and `provide_rate_limited`. */
  readonly retryable: boolean;
  constructor(public readonly status: number, public readonly error: string, public readonly detail: string) {
    super(`tool refused (${status} ${error}): ${detail}`);
    this.name = "ToolProvideRefusedError";
    this.retryable = error === "tool_name_settling" || error === "provide_rate_limited";
  }
}

/**
 * `409 tool_name_held`: the tool's name is already registered on the connected node — by a Rust tool, a bridge or
 * another principal's stream — or another node provides it, and a stream provides only a name no other node does. The
 * node refuses a second registrant rather than let it take the first one's calls. Your own principal's open stream is
 * not a holder: a new `serveTool` of the name takes it over (but see {@link ToolNameSettlingError}).
 */
export class ToolNameHeldError extends ToolProvideRefusedError {
  constructor(error: string, detail: string) {
    super(409, error, detail);
    this.name = "ToolNameHeldError";
  }
}

/**
 * `409 tool_name_settling`: another open of the same name by your own principal is still being made on the connected
 * node. Retryable: open again in a moment.
 */
export class ToolNameSettlingError extends ToolProvideRefusedError {
  constructor(error: string, detail: string) {
    super(409, error, detail);
    this.name = "ToolNameSettlingError";
  }
}

/**
 * The node sent a `serveTool` stream an event this SDK cannot read (`event` names it): not JSON, not an object, or
 * missing a field. The stream is not read further — fail fast rather than skip a call.
 */
export class ToolProtocolError extends Error {
  constructor(public readonly event: string, message: string) {
    super(`malformed \`${event}\` event on the tool stream: ${message}`);
    this.name = "ToolProtocolError";
  }
}

/**
 * The node ended a `serveTool` stream: `reason` `taken_over` (a new stream of your principal took the name over),
 * `superseded` (a newer registration of the name on the node serves it), `overflowed` (the stream's events were not
 * read), `shutting_down` (the node is shutting down), `provided_elsewhere` (another node provides the name now), or
 * `stream_ended` (it ended without saying why: the connection closed, or broke — then the read error is `cause`). Not
 * thrown when you end the iteration or abort its `signal`.
 */
export class ToolWithdrawnError extends Error {
  /** The read error behind a `stream_ended` that broke, if any. */
  readonly cause?: unknown;
  constructor(public readonly reason: string, message: string, cause?: unknown) {
    super(`tool stream withdrawn (${reason}): ${message}`);
    this.name = "ToolWithdrawnError";
    if (cause !== undefined) this.cause = cause;
  }
}

/**
 * HTTP 403 on the provide routes (#974): the token lacks the scope `mcp:provide` (`requiredScope` names it), or
 * `respondTool` answered a call handed to a stream another principal opened (`error` `not_your_stream`).
 */
export class ToolProvideForbiddenError extends Error {
  readonly status = 403;
  constructor(public readonly error: string, message: string, public readonly requiredScope?: string) {
    super(message);
    this.name = "ToolProvideForbiddenError";
  }
}

/**
 * `respondTool` was answered `404 unknown_call`: no call with that id is waiting — it was answered already, cancelled
 * (the node stopped waiting for it), or its stream ended. Nothing was delivered.
 */
export class UnknownToolCallError extends Error {
  readonly status = 404;
  constructor(public readonly callId: string, message: string) {
    super(message);
    this.name = "UnknownToolCallError";
  }
}

/** The typed error for a refused provide route, or `undefined` for one it does not type. */
export function provideRefusal(status: number, body: unknown): Error | undefined {
  const b = (body ?? {}) as { error?: string; detail?: string; message?: string; required_scope?: string };
  const error = String(b.error ?? "refused");
  const detail = String(b.detail ?? b.message ?? "");
  if (status === 403) return new ToolProvideForbiddenError(error, detail || error, b.required_scope);
  if (status === 409) {
    return error === "tool_name_settling" ? new ToolNameSettlingError(error, detail) : new ToolNameHeldError(error, detail);
  }
  if (status === 400 || status === 413 || status === 429 || status === 503) return new ToolProvideRefusedError(status, error, detail);
  return undefined;
}

/** The `[[schedule]]` TOML a {@link ScheduleDeclaration} declares — what `scheduleRuns` sends. */
export function scheduleToml(decl: ScheduleDeclaration): string {
  const q = tomlBasicString;
  const lines = [
    "[[schedule]]",
    `id = ${q(decl.id)}`,
    `period_secs = ${wholeNumber(decl.periodSecs, "periodSecs")}`,
    `phase_secs = ${wholeNumber(decl.phaseSecs ?? 0, "phaseSecs")}`,
    `on_missed = ${q(decl.onMissed ?? "skip")}`,
    "[schedule.holders]",
    `ns = ${q(decl.holders.ns)}`,
    `name = ${q(decl.holders.name)}`,
  ];
  return lines.join("\n") + "\n";
}

/**
 * `value` as a TOML basic string (TOML 1.0 § String): `"` and `\\` escaped, the controls TOML forbids raw (U+0000–U+001F
 * and U+007F) as their short escape or `\\uXXXX`, every other character — a non-BMP one included — written as itself.
 * Not JSON's escaping: `JSON.stringify` leaves U+007F raw, which TOML refuses. A lone surrogate is written raw, which
 * no TOML reader accepts; every value it writes for the gateway is ASCII-checked server-side, so such a value is
 * refused there either way.
 */
export function tomlBasicString(value: string): string {
  const short: Record<string, string> = { "\b": "\\b", "\t": "\\t", "\n": "\\n", "\f": "\\f", "\r": "\\r", '"': '\\"', "\\": "\\\\" };
  let out = '"';
  for (const ch of value) {
    const code = ch.codePointAt(0)!;
    if (short[ch] !== undefined) out += short[ch];
    else if (code < 0x20 || code === 0x7f) out += "\\u" + code.toString(16).toUpperCase().padStart(4, "0");
    else out += ch;
  }
  return out + '"';
}

function wholeNumber(v: number, field: string): number {
  if (!Number.isInteger(v) || v < 0) throw new RangeError(`${field} must be a whole number of seconds, got ${v}`);
  return v;
}

/**
 * The gateway refused a **protected key** on a raw KV route (HTTP 403 `protected_key`). `set`, `delete`,
 * `setWithMinAcks` and `consistentSet` write application keys only (`ckpt/`, `manifest/`, `schemas/`,
 * your own namespaces), and `get`, `consistentGet`, `scanPrefix` and `keys` (for a prefix inside a namespace
 * whose names are hidden) read them only; a key in a namespace the substrate or a companion owns (`sys/`,
 * `grp/`, `cap/`, `prompts/`, `log/`, `mailbox/`, …) is written and read through its own route, which
 * `message` names.
 */
export class ProtectedKeyError extends Error {
  readonly status = 403;
  constructor(public readonly key: string, message: string) {
    super(message);
    this.name = "ProtectedKeyError";
  }
}

/**
 * The gateway refused a **protected log stream** (HTTP 403 `protected_stream`): `append` and
 * `compactLog` refuse a stream under `cn/`, `wiki/` or `reason/`, which the commitment net, a wiki and
 * `mycelium-reason` write through themselves, and `scanLog`, `subscribeLog` and `subscribeLogGroup` refuse to
 * read one (the typed error for the read verbs: 0.2.10). `message` is the gateway's: for a read it names the
 * route that reads the stream where there is one.
 */
export class ProtectedStreamError extends Error {
  readonly status = 403;
  constructor(public readonly stream: string, message: string) {
    super(message);
    this.name = "ProtectedStreamError";
  }
}

/**
 * The gateway refused a **protected consensus slot** (HTTP 403 `protected_slot`, 0.2.10): `crossGroupPropose`
 * proposes on application slots only. A slot in a family a component or one of the substrate's own verbs
 * proposes in — `cn/` (a commitment's award), `clog/` (a consumer group's claim), `electorate/`, `ae-seat/`,
 * `lock/`, `leader/`, `consistent/` — is refused before anything is proposed; `message` names the
 * route or the component that proposes in it (`distributedLock`, `electLeader`, `consistentSet` for the last
 * three).
 */
export class ProtectedSlotError extends Error {
  readonly status = 403;
  constructor(public readonly slot: string, message: string) {
    super(message);
    this.name = "ProtectedSlotError";
  }
}

/**
 * A consensus write that did not commit **your** value: the slot was decided for another (HTTP 409
 * `{"ok": false, "error": "superseded"}`, substrate 2.30.0+ — the normal answer to a concurrent loser).
 *
 * Thrown by `consistentSet`, `crossGroupPropose`, `distributedLock` and `electLeader` (0.2.4; the Python
 * SDK's `SupersededError` since 0.2.8). Before, these threw a plain `Error` naming the status, which a
 * caller could tell apart from a topology refusal only by reading the message. Read the decided value
 * with `consistentGet`. A timeout (504, a `TimeoutError`) and the other 409s — `topology_unsatisfied` —
 * stay what they were: a timeout does not mean the value lost.
 */
export class SupersededError extends Error {
  readonly status = 409;
  constructor(message = "the slot was decided for another value (409 superseded)") {
    super(message);
    this.name = "SupersededError";
  }
}

/**
 * A lock or a leadership was won too late: its lease had run out before the decision was made (HTTP 409 `expired_before_grant`). Nobody holds it
 * through this call, and nobody else has to have wanted it, so it is no {@link SupersededError}: try again, or ask for a longer lease.
 */
export class ExpiredBeforeGrantError extends Error {
  readonly status = 409;
  constructor() {
    super("won too late: the lease had run out before the decision was made (409 expired_before_grant); try again, or ask for a longer lease");
    this.name = "ExpiredBeforeGrantError";
  }
}

/**
 * The node a call went to restarted while the call was under way (HTTP 504 `callee_restarted`).
 *
 * **Unknown, as a timeout is, never a negative**: its last process may have run the call; its new one did not. So its `name` is
 * `TimeoutError`, and it comes sooner. Send the call again only if it may run twice.
 */
export class CalleeRestartedError extends Error {
  readonly status = 504;
  constructor(what: string) {
    super(`${what}: the target restarted; the call may have run, or not`);
    this.name = "TimeoutError";
  }
}

/**
 * The node a call went to is full and **did not run it** (HTTP 503 `busy`). Sending the call again is safe: it runs once. Wait a moment
 * first, and longer each time; the SDK does not send it again by itself.
 */
export class CalleeBusyError extends Error {
  readonly status = 503;
  constructor(what: string) {
    super(`${what}: the target is full and did not run the call`);
    this.name = "CalleeBusyError";
  }
}

/**
 * The node a call went to refused it, and says why (HTTP 403 `refused_by_provider`): `reason`, a stable name such as `not_a_named_gateway` or
 * `action_denied`, `detail`, a sentence, and `data`, what else it said.
 *
 * **Nothing ran, unless `mayHaveRun`**: a call whose authority ended while it ran (`cancelled`, HTTP 409) may have done some or all of its work. That is
 * the target's word, which nobody signed: repeat only what can be done twice. What a program answers is never this error, whatever it looks like.
 */
export class CalleeRefusedError extends Error {
  readonly reason: string;
  readonly detail: string;
  readonly data: unknown;
  constructor(what: string, readonly status: number, answer: { reason?: string; detail?: string; data?: unknown }) {
    const reason = answer.reason || "refused";
    super(`${what}: the target refused the call (${reason}): ${answer.detail ?? ""}`);
    this.name = "CalleeRefusedError";
    this.reason = reason;
    this.detail = answer.detail ?? "";
    this.data = answer.data ?? null;
  }
  get mayHaveRun(): boolean {
    return this.reason === "cancelled";
  }
  /** The mandate or grant presented is revoked and will never be admitted again: send the call without it, or with a new one. */
  get mandateRevoked(): boolean {
    return (this.data as { detail?: unknown } | null)?.detail === "mandate_revoked";
  }
}

/** A stream refused `403 protected_kind` at open, as the typed error; any other refusal stays the generic one. */
function protectedKindRefusal(kind: string): (status: number, body: unknown) => Error | undefined {
  return (status, body) => {
    const b = body as { error?: string; kind?: string; message?: string } | undefined;
    if (status === 403 && b?.error === "protected_kind") {
      return new ProtectedKindError(String(b.kind ?? kind), String(b.message ?? b.error));
    }
    return undefined;
  };
}

/** The key, stream or slot a write names, for the refusal that names it back. */
type Subject = { key?: string; stream?: string; slot?: string };

/** A log subscription refused at open for a component-owned stream: `403 protected_stream`, as the typed error. */
function streamRefusal(stream: string): (status: number, body: unknown) => Error | undefined {
  return (status, body) => {
    const b = body as { error?: string; message?: string } | undefined;
    return status === 403 && b?.error === "protected_stream"
      ? new ProtectedStreamError(stream, String(b.message ?? "protected stream"))
      : undefined;
  };
}

/** One open grant request, as `GET /gateway/grants/pending` lists it (adopter-surface X3). */
export interface PendingGrant {
  key: string;
  agent: string;
  request: string;
  /** The node that asked, `node:{id}`: the gateway lists a request only if this node signed it. */
  asked_by?: string;
  tool: string;
  arguments_digest: string;
  policy_revision?: string | null;
  requested_at_ms: number;
  expires_at_ms: number;
  /** The arguments a human reads, or their withheld rendering (`{withheld, class, bytes}`) under the data-class policy. */
  arguments?: unknown;
  /** The arguments' class by name, when the agent's policy declares one. */
  arguments_class?: string | null;
  [field: string]: unknown;
}

/** The value of a read, `null` where the gateway says `"found": false`. An answer without that word is not the gateway's: an error. */
function found(route: string, answer: unknown): Buffer | null {
  const data = answer as { found?: unknown; value_b64?: unknown } | null;
  if (data?.found === false) return null;
  if (data?.found === true && typeof data.value_b64 === "string") return fromb64(data.value_b64);
  throw new Error(`GET ${route}: the answer does not say whether the key was found`);
}

/** One row of `grantsIssued`: what became of one holder's request. */
export interface IssuedGrant {
  /** `grant/{agent}/{request}`. */
  key: string;
  /**
   * `live`, `ended`, `revoked`, or `barred` (no door takes the grant for a new call, and `grantRevoke` still stops what runs under it);
   * `issued_elsewhere`, with the `issuer` whose node can revoke it; `unreadable`; `refused`, `expired` or `pending`, where no grant
   * was issued.
   */
  state: "live" | "ended" | "revoked" | "barred" | "issued_elsewhere" | "unreadable" | "refused" | "expired" | "pending";
  /** The signed grant, where this node issued one. */
  grant?: SignedMandateGrant;
  arguments?: unknown;
  issuer?: string;
}

/** Whether an audit record counts, on what basis or why not, and what is known of the key that signed it. */
export interface AuditStanding {
  is: "attested" | "unattested" | "conflict";
  basis: string;
  why: string;
  key: "current" | "past" | "retired" | "stolen" | null;
  seen_at_ms: number | null;
}

/** One sealed record. */
export interface AuditRecord {
  seq: number;
  hlc: number | string;
  principal: string;
  action: string;
  target: string;
  outcome: string;
  detail: string | null;
  content_hash: string;
  standing: AuditStanding;
}

/** One node's stream. */
export interface AuditStream {
  node: string;
  count: number;
  /** How many records stand on what, and how many do not and why: `{"attested:current_key": 12}`. */
  standing: Record<string, number>;
  conflict_from_seq: number | null;
  verify_error: string | null;
  head_hash: string | null;
  records: AuditRecord[];
  [field: string]: unknown;
}

/** The answer of `audit`. */
export interface AuditAnswer {
  streams: AuditStream[];
  refusals_not_recorded: { presenters: number; most: unknown[] };
}

/**
 * Whether a record of `audit` counts: its `standing` is `attested`. `unattested`, `conflict` and a record without a standing do not;
 * `record.standing.why` says what is missing.
 */
export function auditStands(record: { standing?: { is?: string } | null }): boolean {
  return record.standing?.is === "attested";
}

/**
 * One event of `grantsStream`: a request record (`event: "grant_request"`), an answer (`event: "grant_answered"`,
 * with `outcome` issued · refused · revoked) or an expiry (`event: "grant_expired"`).
 */
export interface GrantEvent {
  event: "grant_request" | "grant_answered" | "grant_expired";
  request?: string;
  key?: string;
  [field: string]: unknown;
}

/** `grantDecide`'s options: an issue's `ttlSecs`, a refusal's `reason`, and a `signer` with the `node` it addresses. */
export interface GrantDecideOptions { ttlSecs?: number; reason?: string; signer?: ClientSigner; node?: string }

/** The answer to a grant decision: the record written and its receipt's rung. */
export interface GrantAnswer {
  ok: boolean;
  key: string;
  operation_id: string;
  local_durability: string;
  [field: string]: unknown;
}

/** The timeout of a request when the caller sets none, in ms. */
const DEFAULT_TIMEOUT_MS = 30_000;
/**
 * The timeout of a call that waits on consensus, when the caller sets none, in ms. The gateway answers within 37 s with the
 * node's defaults, and an election within 39: three ballots of two 5 s phases, the pauses between them, and what it waits for other proposers.
 */
const CONSENSUS_TIMEOUT_MS = 45_000;

export class MyceliumAgent {
  private readonly base: string;
  private readonly timeout: number;
  private readonly consensusTimeout: number;
  private readonly auth: Record<string, string>;
  private _nodeId: string | null = null;

  /**
   * @param host    Gateway host (default "127.0.0.1")
   * @param port    HTTP port the Mycelium node listens on (default 7946)
   * @param timeout Default request timeout in milliseconds. Unless you set it, the calls that wait on consensus
   *                (`consistentSet`, `distributedLock`, `electLeader`, `crossGroupPropose`) have 45_000 and every
   *                other call 30_000
   * @param opts    `{ token, scheme }` — gateway bearer (defaults to `MYCELIUM_GATEWAY_TOKEN`) and
   *                `"http"` (default) or `"https"` for a gateway serving TLS
   */
  constructor(
    host = "127.0.0.1",
    port = 7946,
    timeout?: number,
    opts: AuthOptions = {},
  ) {
    this.base = baseUrl(host, port, opts.scheme);
    this.timeout = timeout ?? DEFAULT_TIMEOUT_MS;
    this.consensusTimeout = timeout ?? CONSENSUS_TIMEOUT_MS;
    this.auth = requestHeaders(resolveToken(opts.token));
  }

  // ── Internals ─────────────────────────────────────────────────────────────

  private async _get(path: string, params?: Record<string, string>, subject?: Subject): Promise<unknown> {
    const url = new URL(path, this.base);
    if (params) {
      for (const [k, v] of Object.entries(params)) url.searchParams.set(k, v);
    }
    const resp = await nodeFetch(this.base, `${url.pathname}${url.search}`, {
      headers: this.auth,
      signal: AbortSignal.timeout(this.timeout),
    });
    // A raw KV read of an owned key (0.2.10): the typed refusal the write verbs throw, naming the route that
    // reads the namespace. Every other failure stays the error it was.
    // A log read of a component-owned stream (0.2.10) is the same, as `protected_stream`.
    if (resp.status === 403 && (subject?.key !== undefined || subject?.stream !== undefined)) {
      let body: { error?: string; message?: string } = {};
      try { body = JSON.parse(await resp.text()) ?? {}; } catch { /* not JSON: fall through */ }
      if (body.error === "protected_key" && subject.key !== undefined) {
        throw new ProtectedKeyError(subject.key, body.message ?? "protected key");
      }
      if (body.error === "protected_stream" && subject.stream !== undefined) {
        throw new ProtectedStreamError(subject.stream, body.message ?? "protected stream");
      }
    }
    if (!resp.ok) throw new Error(`GET ${path} failed: ${resp.status}`);
    // Lossless: a 64-bit integer above 2^53 arrives as a decimal string, not a rounded double (S1).
    return parseLossless(await resp.text());
  }

  /**
   * `subject` names the key or stream a write carries, so a `protected_key` / `protected_stream`
   * refusal can say which one it was.
   */
  private async _post(path: string, body: unknown, subject: Subject = {}, timeoutMs = this.timeout): Promise<unknown> {
    const resp = await nodeFetch(this.base, path, {
      method: "POST",
      headers: { "content-type": "application/json", ...this.auth },
      // A `bigint` in the body is written as a bare JSON integer, exactly (S1).
      body: stringifyLossless(body),
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (!resp.ok) await this._fail("POST", path, resp, subject);
    return parseLossless(await resp.text());
  }

  private async _delete(path: string, subject: Subject = {}): Promise<void> {
    const resp = await nodeFetch(this.base, path, {
      method: "DELETE",
      headers: this.auth,
      signal: AbortSignal.timeout(this.timeout),
    });
    if (!resp.ok) await this._fail("DELETE", path, resp, subject);
  }

  /** Throws for a non-2xx answer: the typed refusals by their `error` code, else the status and body. */
  private async _fail(method: string, path: string, resp: Response, subject: Subject): Promise<never> {
    const text = await resp.text().catch(() => "");
    if (resp.status === 403 || resp.status === 409) {
      let body: { error?: string; reason?: string; detail?: string; data?: unknown } = {};
      try { body = (parseLossless(text) as typeof body) ?? {}; } catch { /* not JSON: fall through */ }
      if (body.error === "refused_by_provider") throw new CalleeRefusedError(`${method} ${path}`, resp.status, body);
    }
    if (resp.status === 403) {
      let body: { error?: string; kind?: string; message?: string } = {};
      try { body = JSON.parse(text) ?? {}; } catch { /* not JSON: fall through */ }
      if (body.error === "protected_kind") {
        throw new ProtectedKindError(body.kind ?? "", body.message ?? "protected kind");
      }
      if (body.error === "protected_key") {
        throw new ProtectedKeyError(subject.key ?? "", body.message ?? "protected key");
      }
      if (body.error === "protected_stream") {
        throw new ProtectedStreamError(subject.stream ?? "", body.message ?? "protected stream");
      }
      if (body.error === "protected_slot") {
        throw new ProtectedSlotError(subject.slot ?? "", body.message ?? "protected slot");
      }
    }
    if (resp.status === 409) {
      let body: { error?: string } = {};
      try { body = JSON.parse(text) ?? {}; } catch { /* not JSON: fall through */ }
      if (body.error === "superseded") throw new SupersededError();
      if (body.error === "expired_before_grant") throw new ExpiredBeforeGrantError();
    }
    if (resp.status === 503) {
      let body: { error?: string } = {};
      try { body = JSON.parse(text) ?? {}; } catch { /* not JSON: fall through */ }
      if (body.error === "busy") throw new CalleeBusyError(`${method} ${path}`);
    }
    // 504 is the gateway's answer to an expired deadline (`rpc/call`, `scatter`): a
    // `TimeoutError`, as the README promises and the Python SDK raises — not a generic failure.
    if (resp.status === 504) {
      let body: { error?: string } = {};
      try { body = JSON.parse(text) ?? {}; } catch { /* not JSON: fall through */ }
      if (body.error === "callee_restarted") throw new CalleeRestartedError(`${method} ${path}`);
      throw Object.assign(new Error(`${method} ${path} timed out: ${text}`), { name: "TimeoutError" });
    }
    throw new Error(`${method} ${path} failed: ${resp.status} ${text}`);
  }

  private _sseUrl(path: string, params?: Record<string, string>): string {
    const url = new URL(path, this.base);
    if (params) {
      for (const [k, v] of Object.entries(params)) url.searchParams.set(k, v);
    }
    return url.toString();
  }

  // ── Federated domains ─────────────────────────────────────────────────────

  /**
   * The federation verbs on this node's gateway (item 2 row 11): discover a partner domain, read
   * the exports it granted us, and call one. Shares this agent's base URL, bearer and timeout.
   *
   * See `./federation` — the one thing to read first is what a refusal's `sent` and `delivery`
   * fields mean, because `delivery: "unknown"` is not a failure.
   */
  federation(): Federation {
    return new Federation(this.base, this.auth, this.timeout);
  }

  /**
   * The artifact catalogue's gateway door (plan A3): publish an **already-signed** catalogue line
   * into the gossiped `installable/` catalogue. The key stays with the publisher; the bytes stay
   * at the library. See `./artifacts`.
   */
  artifacts(): Artifacts {
    return new Artifacts(this.base, this.auth, this.timeout);
  }

  // ── Introspection ─────────────────────────────────────────────────────────

  /** Returns `{ status: "ok", node_id: "..." }`. */
  async health(): Promise<{ status: string; node_id: string; api?: number; [field: string]: unknown }> {
    return this._get("/health") as Promise<{ status: string; node_id: string; api?: number }>;
  }

  /** Returns a snapshot of store statistics. */
  async stats(): Promise<Record<string, unknown>> {
    return this._get("/stats") as Promise<Record<string, unknown>>;
  }

  /** This node's `"ip:port"` identifier (cached after first call). */
  get nodeId(): Promise<string> {
    if (this._nodeId) return Promise.resolve(this._nodeId);
    return this.health().then((h) => {
      this._nodeId = h.node_id;
      return h.node_id;
    });
  }

  // ── Capability advertisement ──────────────────────────────────────────────

  /**
   * Advertises a capability on the mesh. Re-asserted every `intervalSecs` so
   * late joiners discover it. Returns a `CapabilityHandle`; call `.drop()` or
   * use `await using` to retract.
   *
   * Pass `leaseSecs` to bind the advertisement to THIS process's liveness:
   * the node retracts it unless `handle.heartbeat()` is called within every
   * `leaseSecs` window (beat at `leaseSecs / 3` for margin). Without it the
   * node's refresh task keeps the advert alive until `.drop()` or node
   * shutdown — which outlives a crashed client.
   */
  async advertiseCapability(
    ns: string,
    name: string,
    options: {
      intervalSecs?: number;
      leaseSecs?: number;
      attributes?: Record<string, unknown>;
      authorizedCallers?: string[];
    } = {},
  ): Promise<CapabilityHandle> {
    const data = await this._post("/gateway/capability/advertise", {
      ns,
      name,
      interval_secs: timerPeriod(options.intervalSecs ?? 30, "intervalSecs"),
      ...(options.leaseSecs !== undefined ? { lease_secs: timerPeriod(options.leaseSecs, "leaseSecs") } : {}),
      attributes: options.attributes ?? {},
      authorized_callers: options.authorizedCallers ?? [],
    }) as { handle_id: string };
    const handleId = data.handle_id;
    return new CapabilityHandle(
      handleId,
      async () => {
        await this._delete(`/gateway/capability/${pathSegment(handleId)}`);
      },
      options.leaseSecs !== undefined
        ? async () => {
            await this._post(`/gateway/capability/${pathSegment(handleId)}/heartbeat`, {});
          }
        : undefined,
    );
  }

  /**
   * Declare a unit file's capabilities, requirements and groups on the node, under one handle
   * (design-time-tooling.md Q2). Pass the file's **text** — read it yourself (`fs.readFile`); the node
   * parses and validates it with its own loader, so this SDK carries no TOML parser. Hosting sections
   * (`[hosts]`, `[[presence]]`, `[[activation]]`, `[[serve]]`) are a stem's and are refused (422), as is
   * `[[schedule]]`, which runs only while something supplies its work: {@link runSchedule} (adopter-surface Y12). The handle's
   * `drop()` retracts the whole unit; with `leaseSecs`, call `heartbeat()` within every window.
   */
  async declareUnits(
    tomlText: string,
    options: { intervalSecs?: number; leaseSecs?: number } = {},
  ): Promise<UnitHandle> {
    const data = (await this._post("/gateway/units/declare", {
      toml: tomlText,
      interval_secs: timerPeriod(options.intervalSecs ?? 30, "intervalSecs"),
      ...(options.leaseSecs !== undefined ? { lease_secs: timerPeriod(options.leaseSecs, "leaseSecs") } : {}),
    })) as {
      handle_id: string;
      principal: string | null;
      declared: { capabilities: number; requirements: number; groups: number };
      not_enforced: string[];
    };
    const handleId = data.handle_id;
    return new UnitHandle(
      handleId,
      async () => {
        await this._delete(`/gateway/capability/${pathSegment(handleId)}`);
      },
      options.leaseSecs !== undefined
        ? async () => {
            await this._post(`/gateway/capability/${pathSegment(handleId)}/heartbeat`, {});
          }
        : undefined,
      data.principal,
      data.declared,
      data.not_enforced,
    );
  }

  // ── Grants (adopter-surface X3's door, the supervisor's side) ────────────

  /**
   * `GET /gateway/grants/pending` (`grant:read`): the agents' open grant requests on this node, oldest first —
   * each with its `key` (`grant/{agent}/{request}`), `agent`, `request`, `tool`, `arguments_digest` and the
   * rendering a human approves, `policy_revision`, `requested_at_ms`, `expires_at_ms`. A request answered or
   * expired is not listed.
   */
  async grantsPending(): Promise<PendingGrant[]> {
    const data = (await this._get("/gateway/grants/pending")) as { pending?: PendingGrant[] };
    return data.pending ?? [];
  }

  /**
   * `GET /gateway/grants/issued/{request}` (`grant:read`): what became of the requests with this id, one row for each holder that
   * has one, for a supervisor about to revoke.
   */
  async grantsIssued(request: string): Promise<IssuedGrant[]> {
    const data = (await this._get(`/gateway/grants/issued/${pathSegment(request)}`)) as { grants?: IssuedGrant[] };
    return data.grants ?? [];
  }

  // ── The audit trail ───────────────────────────────────────────────────────

  /**
   * `GET /gateway/audit` (`audit:read`; a node built with `compliance`): the audit streams this node holds, and for each record
   * whether it stands ({@link auditStands}). `node` asks for one stream, `limit` for the newest records of each.
   */
  async audit(options: { node?: string; limit?: number } = {}): Promise<AuditAnswer> {
    const params: Record<string, string> = {};
    if (options.node !== undefined) params.node = options.node;
    if (options.limit !== undefined) params.limit = String(options.limit);
    return (await this._get("/gateway/audit", params)) as AuditAnswer;
  }

  /**
   * `POST /gateway/grants/{agent}/{request}` (`grant:issue`, or `grant:relay` with `signer`): answer a pending
   * request. `record` is the request as `grantsPending()` lists it or `grantsStream()` reports it, and the decision
   * **names what was decided on** (identity-and-lifecycle I7-S): its tool, resource, arguments digest and expiry
   * ({@link shownFromRecord}) — signed inside the decision with `signer`, sent beside it without, which a gateway from 2.46.0 refuses. The node compares
   * them with its own record and refuses a difference by name (409 `decision_names_another_request`), so a record
   * rewritten after it was read here is not the one decided; one disagreeing with itself is 409 `unreadable_request`.
   * With `signer` — a {@link ClientSigner} for a principal holding a client certificate and `grant:issue` at
   * the node — the decision is signed (identity-and-lifecycle I3): the node records the signer as its actor, so this
   * client's own bearer needs only `grant:relay`. It is addressed to `node`, read from `GET /health` when not given;
   * `agent` is then the holder's principal, as the pending list names it.
   *
   * `decision` is `"issue"` or `"refuse"`; `ttlSecs` bounds an issued grant (default 300, at most 3 600); `reason` is
   * shown to the agent on a refusal. Issuing is itself an action the node's evaluator decides (D22). Returns the
   * route's answer: the record's `key`, the write's `operation_id` and `local_durability`. Every refusal is thrown,
   * its body's `error` naming it:
   * - the scope: 403 `insufficient scope` (neither `grant:issue` nor `grant:relay`);
   * - the request: 400 `bad_request`; 400 `malformed_request_id` (an id no Mycelium door makes: no grant is issued on it);
   *   409 `revocation_key_taken` (something stands where the grant's revocation would go, so no door would take it: have the
   *   agent ask again); 404 `unknown_request`; 409 `not_a_member` (an agent on no member node this
   *   gateway knows); 409 `unreadable_request`; 409 `already_answered`; 410 `expired`; 409 `decision_in_flight` while
   *   another decision on the request is being answered at that node — retry, and it answers `already_answered` once
   *   that one is written;
   * - a signed decision: 400 `decision_signature_malformed`; 403 `not_the_decider` (another key, a superseded one,
   *   or terms the signature does not cover); 403 `decision_wrong_fleet`; 403 `decision_retargeted`; 409 `not_addressed_here`; 403 `stale`; 403
   *   `decider_lacks_scope`; 403 `decision_unverifiable` (the node has no identity); 409
   *   `gateway_identity_issuer_unset`; 403 `decision_grade_mismatch` (a body naming a grade other than the one
   *   recorded for its key — a service's is `service`; identity-and-lifecycle I7);
   * - no `signer`: 403 `decision_unsigned`, whichever scope the bearer holds, at a gateway from 2.46.0;
   * - the policy: 403 with the evaluator's reason (the actor — the decider of a signed decision — is not permitted),
   *   or 403 `no_evaluator`;
   * - the node's memory of its answers (I7-S): 409 `already_answered` also when the node's own journal holds the
   *   answer and the KV no longer does; 409 `decision_predates_start` (a signed issue, at a node that cannot vouch for
   *   an earlier process's answers — no `[persistence]`, a journal created at this start, or one it could not read —
   *   signed before its start plus `max_clock_drift_ms`: sign again then);
   * - the answer: 403 `no_identity` (the node cannot sign a grant); 409 `already_revoked` (a later checkpoint of this
   *   node's stands beside the request); 503 `not_durable` (not on disk — the WAL or the node's decision journal; the
   *   request is still pending — retry); 500 `serialise`.
   */
  async grantDecide(record: PendingGrant | GrantEvent, decision: "issue" | "refuse", options: GrantDecideOptions = {}): Promise<GrantAnswer> {
    const { agent, request } = record;
    if (typeof agent !== "string" || typeof request !== "string") throw new Error("a request record names its agent and request");
    const shown = shownFromRecord(record as Record<string, unknown>);
    if (decision !== "issue" && decision !== "refuse") throw new Error('decision must be "issue" or "refuse"');
    const signed = options.signer
      ? options.signer.signGrantDecision(options.node ?? (await this.nodeId), agent, request, decision, {
          ttlSecs: decision === "issue" ? options.ttlSecs : undefined,
          reason: decision === "refuse" ? options.reason : undefined,
          shown,
        })
      : undefined;
    return (await this._post(`/gateway/grants/${pathSegment(agent)}/${pathSegment(request)}`, {
      decision,
      ...(options.ttlSecs !== undefined ? { ttl_secs: options.ttlSecs } : {}),
      ...(options.reason !== undefined ? { reason: options.reason } : {}),
      ...(signed ? { signed } : { shown }),
    })) as GrantAnswer;
  }

  /**
   * `GET /gateway/grants/stream` (`grant:read`): the open grant requests as they come. Each event is a
   * `grant_request` (a request record, with its `key`), a `grant_answered` (`request`, `node` that answered, `outcome` issued · refused ·
   * revoked, and for an issue and a refusal `issuer`, `reason`; an issue then a revocation is two) or a `grant_expired` (a reported request that
   * lapsed unanswered); the `event` field names which. On connect the requests standing now come first,
   * then each new one as it lands; a request is reported once. Return from the loop to stop.
   */
  async *grantsStream(options: { signal?: AbortSignal } = {}): AsyncGenerator<GrantEvent> {
    const url = this._sseUrl("/gateway/grants/stream");
    yield* sseStream<GrantEvent>({ url, base: this.base, headers: this.auth }, (data, event) => {
      const raw = parseLossless(data) as Record<string, unknown>;
      return { ...raw, event: (typeof event === "string" && event) || "grant_request" } as GrantEvent;
    }, { signal: options.signal });
  }

  /**
   * `POST /gateway/grants/{agent}/{request}/revoke` (`grant:issue` or `grant:relay`, with `signer`, signed as
   * {@link grantDecide} signs; without one a gateway from 2.46.0 answers 403 `decision_unsigned`): revoke an issued grant, at the node that issued it. Revoking is an action the node's
   * evaluator decides (`grant.revoke`). The grant is refused at every door afterwards, and work running under it is
   * stopped. Returns the route's answer: the revoking checkpoint's key, operation id and local durability. Every refusal
   * is thrown, its body's `error` naming it:
   * - the scope: 403 `insufficient scope`;
   * - the grant: 400 `bad_request`; 404 `not_issued`; 409 `unreadable_grant`; 409 `not_the_issuer` (revoke at the
   *   node that issued it); 409 `already_revoked`; 409 `decision_in_flight` while another decision on the grant is
   *   being answered at that node — retry, and it answers `already_revoked` once that one is written;
   * - a signed revocation: the signed-decision refusals {@link grantDecide} lists;
   * - the policy: 403 with the evaluator's reason, or 403 `no_evaluator`;
   * - the answer: 403 `no_identity` (the node cannot sign the revoking checkpoint); 503 `not_durable` (the WAL did not
   *   take it; the revocation stands in this process only — retry; the node's decision journal is written best-effort
   *   and never refuses a revocation); 503 `superseded` (a member keeps writing over the records; the detail says whether the
   *   grant is refused all the same); 500 `serialise`.
   *   A revocation is never fenced at a node's start, and one a member removed from the KV or wrote over is made
   *   again (I7-S).
   */
  async grantRevoke(agent: string, request: string, options: { reason?: string; signer?: ClientSigner; node?: string } = {}): Promise<GrantAnswer> {
    const signed = options.signer
      ? options.signer.signGrantDecision(options.node ?? (await this.nodeId), agent, request, "revoke", { reason: options.reason })
      : undefined;
    return (await this._post(`/gateway/grants/${pathSegment(agent)}/${pathSegment(request)}/revoke`, {
      ...(options.reason !== undefined ? { reason: options.reason } : {}),
      ...(signed ? { signed } : {}),
    })) as GrantAnswer;
  }

  /**
   * Returns all live providers matching `(ns, name)`.
   * Pass `callerId` to respect `authorized_callers` restrictions.
   */
  async resolveCapability(
    ns: string,
    name: string,
    options: { callerId?: string } = {},
  ): Promise<Array<Record<string, unknown>>> {
    const params: Record<string, string> = { ns, name };
    if (options.callerId) params.caller_id = options.callerId;
    // The gateway answers `{"providers": [...]}`; this returned the envelope as if it were the array.
    const data = await this._get("/gateway/capability/resolve", params) as {
      providers?: Array<Record<string, unknown>>;
    };
    return data.providers ?? [];
  }

  /**
   * Returns demand pressure: `demandPressure > 1.0` signals a supply gap.
   */
  async demand(ns: string, name: string): Promise<DemandStatus> {
    const raw = await this._get("/gateway/demand", { ns, name }) as {
      ns: string; name: string; providers: number; requirers: number; demand_pressure: number;
    };
    return {
      ns: raw.ns,
      name: raw.name,
      providers: raw.providers,
      requirers: raw.requirers,
      demandPressure: raw.demand_pressure,
    };
  }

  // ── Signal mesh ───────────────────────────────────────────────────────────

  /**
   * Fires a signal into the mesh.
   * @param scope `"cluster"` (every node; default), `"group:NAME"`, or `"node:IP:PORT"`.
   * @returns the gateway's `ok`: `true` when the signal was handed to local delivery and queued for
   *   gossip fan-out; `false` when the gossip queue was full (local delivery still occurred). It does
   *   not say any subscriber ran.
   * `options.correlation` and `options.parent` (adopter-surface Y11) ride in the body's `_meta`: read only when an
   * exposure rule on the node selects `signal.emit`, onto that door's decision record.
   */
  async emit(
    kind: string,
    payload: Buffer | Uint8Array = Buffer.alloc(0),
    options: { scope?: string } & CausalOptions = {},
  ): Promise<boolean> {
    const data = await this._post("/gateway/signal/emit", withCausal({
      kind,
      payload_b64: b64(payload),
      scope: options.scope ?? "cluster",
    }, options)) as { ok: boolean };
    return data.ok === true;
  }

  /**
   * Async generator yielding admitted signals of `kind` as SSE events.
   */
  async *onSignal(kind: string, options: { signal?: AbortSignal } = {}): AsyncGenerator<Signal> {
    const url = this._sseUrl(`/gateway/signal/sse/${pathSegment(kind)}`);
    // A kind the stream refuses (`403 protected_kind`: protected work, an RPC reply kind, one of the substrate's
    // own, a hosted capability's) is thrown as ProtectedKindError, not as an SSE failure (0.2.10).
    yield* sseStream<Signal>({ url, base: this.base, headers: this.auth }, (data, event) => {
      const raw = parseLossless(data) as {
        kind?: string; sender: string; payload_b64: string; nonce: number | string;
      };
      return {
        // The kind is the SSE event name; the data object carries it only on newer gateways.
        kind: raw.kind ?? event ?? kind,
        sender: raw.sender,
        payload: fromb64(raw.payload_b64),
        nonce: toBigInt(raw.nonce),
      };
    }, { refusal: protectedKindRefusal(kind), signal: options.signal });
  }

  // ── KV store ──────────────────────────────────────────────────────────────

  /**
   * Reads a key, returns `null` if absent or tombstoned. Application keys only: a key in a namespace the
   * substrate or a companion owns throws {@link ProtectedKeyError} (the gateway's `403 protected_key`), its
   * message naming the route that reads it.
   */
  async get(key: string): Promise<Buffer | null> {
    return found("/gateway/kv", await this._get("/gateway/kv", { key }, { key }));
  }

  /**
   * Writes a key and queues it for gossip; resolves to the write's receipt — rung 1 always, rung 2
   * as `localDurability` (every field `null` on a pre-v2.16.0 gateway).
   */
  async set(key: string, value: Buffer | Uint8Array, opts?: CausalOptions): Promise<KvReceipt> {
    const body: Record<string, unknown> = { key, value_b64: b64(value) };
    // X4: the causal fields at the body's top level (this route has no `_meta`); echoed on the receipt.
    if (opts?.correlation !== undefined) body.correlation = opts.correlation;
    if (opts?.parent !== undefined) body.parent = opts.parent;
    const data = (await this._post("/gateway/kv", body, { key })) as {
      operation_id?: string;
      local_durability?: string;
      local_durability_error?: string;
      local_durability_detail?: string;
      correlation?: string;
      parent?: string;
    } | null;
    return {
      operationId: typeof data?.operation_id === "string" ? data.operation_id : null,
      localDurability: typeof data?.local_durability === "string" ? data.local_durability : null,
      localDurabilityError:
        typeof data?.local_durability_error === "string" ? data.local_durability_error : null,
      localDurabilityDetail:
        typeof data?.local_durability_detail === "string" ? data.local_durability_detail : null,
      correlation: typeof data?.correlation === "string" ? data.correlation : null,
      parent: typeof data?.parent === "string" ? data.parent : null,
    };
  }

  /** Tombstones a key and queues for gossip. */
  async delete(key: string): Promise<void> {
    // The refusal's body is surfaced: it dropped it and threw only `failed: 403`.
    await this._delete(`/gateway/kv?key=${encodeURIComponent(key)}`, { key });
  }

  /**
   * Lists live keys with an optional prefix filter — names, never values. The gateway leaves out the names of
   * the namespaces it hides (grants, mailboxes, the audit chain and its checkpoints, client certificates, mandates, rights, schedules), and a
   * `prefix` inside one of them throws {@link ProtectedKeyError} (`key` is the prefix).
   */
  async keys(prefix = ""): Promise<string[]> {
    const data = await this._get("/gateway/kv/keys", { prefix }, { key: prefix }) as { keys: string[] };
    return data.keys;
  }

  /**
   * Returns all live key-value pairs under `prefix`: one `keys` and a `get` per key, so it throws
   * {@link ProtectedKeyError} for a prefix that lists an owned namespace's keys (their values are refused).
   */
  async scanPrefix(prefix: string): Promise<Record<string, Buffer>> {
    const ks = await this.keys(prefix);
    const pairs = await Promise.all(
      ks.map(async (k) => [k, await this.get(k)] as const),
    );
    return Object.fromEntries(
      pairs.filter(([, v]) => v !== null).map(([k, v]) => [k, v as Buffer]),
    );
  }

  /**
   * Writes `value` and waits for peer acknowledgements.
   *
   * Since the substrate's item 1 PR 4b the gateway asks each peer whether it holds the operation.
   * The count is peers whose store holds this exact write and whose WAL fdatasync returned Ok.
   * Peers that do not answer are unknown, never "did not persist" — a timeout is not evidence the
   * write failed, and the write is applied and gossiped either way.
   * Returns the confirmed peer count on success; throws `TimeoutError` on timeout.
   */
  async setWithMinAcks(
    key: string,
    value: Buffer | Uint8Array,
    minAcks: number,
    options: { timeoutSecs?: number } = {},
  ): Promise<number> {
    const timeoutSecs = options.timeoutSecs ?? 5;
    // The node writes locally before it asks its peers: up to 7 s by default (wal_ack_timeout_ms + gossip_room_timeout_ms).
    const data = await this._post("/gateway/kv/quorum", {
      key,
      value_b64: b64(value),
      min_acks: minAcks,
      timeout_secs: timeoutSecs,
    }, { key }, (timeoutSecs + 10) * 1000) as { ok: boolean; acks_received: number; error?: string };
    if (!data.ok) {
      throw Object.assign(new Error(`set_with_min_acks timeout (${data.acks_received} acks)`), {
        name: "TimeoutError",
        acksReceived: data.acks_received,
      });
    }
    return data.acks_received;
  }

  // ── RPC ───────────────────────────────────────────────────────────────────

  /**
   * Blocking point-to-point RPC call. Throws `TimeoutError` if no reply arrives; a {@link CalleeRestartedError}, as unknown and of the
   * same name, if the target restarted meanwhile; a {@link CalleeRefusedError} if its node refused the call. `timeoutSecs` is
   * whole seconds, a fraction rounded up (the gateway clamps to 1–300).
   *
   * Protected kinds (`mcp.invoke`, `skill.invoke`, `llm.invoke`, and any the operator lists) are
   * refused with `ProtectedKindError`: call tools through `/mcp` and skills through `A2aClient`,
   * where authority is checked.
   */
  async rpcCall(
    target: string,
    method: string,
    payload: Buffer | Uint8Array = Buffer.alloc(0),
    options: { timeoutSecs?: number } = {},
  ): Promise<Buffer> {
    // The route reads `method`. This sent `kind` until 2026-09-25, so every call was a 400.
    const data = await this._post("/gateway/rpc/call", {
      target,
      method,
      payload_b64: b64(payload),
      // Whole seconds: the gateway reads `as_u64()`, and a fraction became its 30 s default silently.
      timeout_secs: wholeSeconds(options.timeoutSecs ?? 5),
    }) as { ok: boolean; result_b64?: string; error?: string };
    if (!data.ok) throw Object.assign(new Error("rpc_call timeout"), { name: "TimeoutError" });
    return fromb64(data.result_b64!);
  }

  /**
   * Async generator yielding incoming RPC requests of `kind`.
   * Call `rpcRespond` for each request to complete the round-trip.
   *
   * On a scoped gateway, serving needs the `mesh:serve` scope (for this stream and for
   * `rpcRespond`). A serving agent should not hold `mesh:write`, which also opens `rpcCall`.
   *
   * **Cancellation** (identity-and-lifecycle I4). When a call's authority lapses — its caller's mandate, or the
   * gateway cancelled it — the node stops waiting: it answers the caller `cancelled`, aborts the request's `signal`,
   * and discards a later `rpcRespond`. That is the node's promise, not yours.
   *
   * `stopsOnCancel: true` is **your** promise: you declare that you stop a call's work when its `signal` aborts, and
   * confirm with `rpcConfirmStopped` once it has stopped. Only a declaring subscriber is served a call under a rule
   * declared cancellable (an undeclared one is refused it, `door_cannot_stop`); the node records a stop it can
   * confirm only on your confirmation, and counts an answer you send more than a second after the stop was asked
   * (`rpc_serve_answered_after_lapse`). A declaring stream reads ahead of you, so a cancel reaches a request you are
   * still working on, whatever else is waiting: the stream is read without pause. What bounds it is the node: it
   * hands a declaring stream at most `readAhead` requests the stream has not yet ended (256 by default and at most;
   * an answer or a confirmation ends one, as does 300 s), and keeps the rest in its own channel, where its admission
   * sees a busy worker. So answer, or confirm, every request you take.
   *
   * ```ts
   * for await (const req of agent.rpcServe("my.method", { stopsOnCancel: true })) {
   *   try {
   *     await agent.rpcRespond(req, await process(req.payload, req.signal));
   *   } catch (e) {
   *     if (req.signal?.aborted) await agent.rpcConfirmStopped(req); else throw e;
   *   }
   * }
   * ```
   */
  async *rpcServe(kind: string, options: { stopsOnCancel?: boolean; readAhead?: number } = {}): AsyncGenerator<RpcRequest> {
    const declared = options.stopsOnCancel === true;
    const readAhead = Math.max(1, Math.min(Math.trunc(options.readAhead ?? READ_AHEAD), READ_AHEAD));
    // Every stream says it reads `cancel` events (a node sends none to a stream that does not, since an older client
    // would read one as a request); a declaring one makes its promise.
    const url = this._sseUrl(`/gateway/rpc/serve/${pathSegment(kind)}`, declared ? { cancel_events: "true", stops_on_cancel: "true", read_ahead: String(readAhead) } : { cancel_events: "true" });
    // The requests handed out and not yet cancelled, so a `cancel` event finds its request. Bounded: the oldest go
    // first — a request that old has long been answered.
    const handed = new Map<string, { abort: AbortController; req: RpcRequest }>();
    // Ends a declaring stream's reader, which is suspended in a read the generator's `return` would wait behind.
    const stop = new AbortController();
    // A kind the node serves itself (`protected_kind`: mcp.invoke, skill.invoke, llm.invoke; `served_in_process`:
    // any kind with a receiver on that node) is refused 403 with a JSON body: thrown as ProtectedKindError.
    const refusal = (status: number, body: unknown): Error | undefined => {
      const b = body as { error?: string; kind?: string; message?: string } | undefined;
      if (status === 403 && (b?.error === "protected_kind" || b?.error === "served_in_process")) {
        return new ProtectedKindError(String(b.kind ?? kind), String(b.message ?? b.error));
      }
      return undefined;
    };
    type Item = { req?: RpcRequest; evicted?: { kind: string; message: string } };
    const items = sseStream<Item>({ url, base: this.base, headers: this.auth }, (data, event) => {
      const raw = parseLossless(data) as {
        kind?: string; nonce_hex: string; sender: string; payload_b64: string; error?: string; message?: string;
        caller?: { principal: string; via: string; scopes: string[]; attested: boolean }; cancel?: boolean; stream?: string;
      };
      // The node took the kind: a terminal `evicted` event, thrown below — never a quiet end of the stream.
      if (event === "evicted" && raw.error === "evicted") {
        return { evicted: { kind: String(raw.kind ?? kind), message: String(raw.message ?? "evicted") } };
      }
      // The node stopped waiting for a call it handed us: its request's signal aborts. Never a request.
      if (event === "cancel" && raw.cancel === true) {
        const key = `${raw.sender} ${raw.nonce_hex}`;
        const held = handed.get(key);
        // This stream's own cancel of a request it handed out: the one ground for a confirmation.
        if (held && raw.stream === held.req.stream) {
          CANCEL_RECEIVED.add(held.req);
          held.abort.abort();
        }
        handed.delete(key);
        return {};
      }
      const abort = new AbortController();
      const req: RpcRequest = {
        // The serve stream's data has no `kind`: it is the SSE event name (sweep 2026-10-06).
        kind: raw.kind ?? event ?? kind,
        nonceHex: raw.nonce_hex,
        sender: raw.sender,
        payload: fromb64(raw.payload_b64),
        signal: abort.signal,
      };
      if (raw.caller) req.caller = raw.caller;
      if (typeof raw.stream === "string") req.stream = raw.stream;
      handed.set(`${req.sender} ${req.nonceHex}`, { abort, req });
      while (handed.size > HANDED_KEPT) handed.delete(handed.keys().next().value as string);
      return { req };
    }, { refusal, signal: stop.signal });
    if (!declared) {
      // Read as you ask: a `cancel` event is seen when you next ask for a request.
      for await (const item of items) {
        if (item.evicted) throw new ServeEvictedError(item.evicted.kind, item.evicted.message);
        if (item.req) yield item.req;
      }
      return;
    }
    // Declared: the stream is read beside you, so a cancel reaches the request you are working on.
    const queue: Array<{ req?: RpcRequest; error?: unknown; end?: true }> = [];
    let wake: (() => void) | undefined;
    const put = (x: { req?: RpcRequest; error?: unknown; end?: true }) => {
      queue.push(x);
      wake?.();
      wake = undefined;
    };
    const pump = (async () => {
      try {
        for await (const item of items) {
          if (item.evicted) {
            put({ error: new ServeEvictedError(item.evicted.kind, item.evicted.message) });
            return;
          }
          if (stop.signal.aborted) return;
          // Never paused (#806's confirm round, C1): a cancel is applied as it arrives, whatever is queued. The node
          // bounds the queue: it hands this stream at most `readAhead` requests it has not ended.
          if (item.req) put({ req: item.req });
        }
        put({ end: true });
      } catch (error) {
        put({ error });
      }
    })();
    try {
      while (true) {
        if (queue.length === 0) await new Promise<void>((resolve) => { wake = resolve; });
        const next = queue.shift()!;
        if (next.end) return;
        if (next.error !== undefined) throw next.error;
        if (next.req) yield next.req;
      }
    } finally {
      stop.abort();
      await pump.catch(() => {});
    }
  }

  /**
   * Confirm that you stopped the work of a request the node cancelled (identity-and-lifecycle I4). Your own word,
   * sent once the work has stopped: it is the only thing the node records a confirmed stop on — a cancel's receipt
   * then reads `Stopped` — and it speaks only for the stream the request came on (`stream`). Resolves `true` when the
   * node took it, `false` when the node refused it (`409`: `not_cancelled`, `stream_required`, `not_your_stream`;
   * nothing is recorded or sent).
   *
   * Throws `CancelNotReceivedError`, sending nothing, unless this request's stream received a `cancel` event for it:
   * the SDK never claims a stop it was not asked for. (An older node, which sends no `cancel` event, would deliver a
   * `"stopped": true` as an empty answer; it is never sent one.)
   */
  async rpcConfirmStopped(request: RpcRequest): Promise<boolean> {
    if (!CANCEL_RECEIVED.has(request)) throw new CancelNotReceivedError(request.nonceHex);
    const path = "/gateway/rpc/respond";
    const resp = await nodeFetch(this.base, path, {
      method: "POST",
      headers: { "content-type": "application/json", ...this.auth },
      body: JSON.stringify({ nonce_hex: request.nonceHex, sender: request.sender, stopped: true, stream: request.stream }),
      signal: AbortSignal.timeout(this.timeout),
    });
    if (resp.status === 409) {
      await resp.text().catch(() => "");
      return false;
    }
    if (!resp.ok) await this._fail("POST", path, resp, {});
    await resp.text().catch(() => "");
    return true;
  }

  /** Sends a reply to an in-flight RPC request. */
  async rpcRespond(request: RpcRequest, result: Buffer | Uint8Array = Buffer.alloc(0)): Promise<void> {
    await this._post("/gateway/rpc/respond", {
      nonce_hex: request.nonceHex,
      sender: request.sender,
      result_b64: b64(result),
      // The stream it came on (I4): an answer speaks only for its own stream's work.
      ...(request.stream !== undefined ? { stream: request.stream } : {}),
    });
  }

  // ── Schedules (adopter-surface Y12) ─────────────────────────────────────────

  /**
   * Declare a `[[schedule]]` through the gateway and receive its runs, for as long as you read them. The node this
   * agent is connected to stands in the schedule's holder band for you: it is a candidate while the stream is open,
   * elected by rendezvous with every other node running the id, and hands you each run it decides while holding.
   * Answer every run with {@link scheduleAck} within one period: an acknowledged run is the slot run; a run you never
   * answer — the stream closed, the process went away — is traced `unacknowledged` and its slot is **not** recorded,
   * so the next holder decides it (on time, or as a missed run under `onMissed`). Ending the iteration (or `signal`)
   * closes the stream and withdraws the candidacy.
   *
   * The node must match `holders` — advertise that capability on it, e.g. with {@link declareUnits}. Scope
   * `schedule:run`. Refusals throw {@link ScheduleRefusedError}.
   */
  async *scheduleRuns(
    decl: ScheduleDeclaration,
    options: { signal?: AbortSignal; onStatus?: (reason: string) => void } = {},
  ): AsyncGenerator<ScheduleRun> {
    const url = this._sseUrl("/gateway/schedules/run", { toml: scheduleToml(decl) });
    const refusal = (status: number, body: unknown): Error | undefined => {
      const b = body as { error?: string; detail?: string } | undefined;
      if (status === 400 || status === 409 || status === 422) {
        return new ScheduleRefusedError(status, String(b?.error ?? "refused"), String(b?.detail ?? ""));
      }
      return undefined;
    };
    type Raw = {
      run_id: string; schedule: string; slot: number; kind: ScheduleRun["kind"]; first_slot: number;
      slot_start_ms: number; operation_id: string;
    };
    const events = sseStream<ScheduleRun | null>({ url, base: this.base, headers: this.auth }, (data, event) => {
      // What the node says when it hands out nothing — `not_eligible` (it does not match `holders`), `warming_up`,
      // `not_holder`, `stood_down`, … — once per change.
      if (event === "status") {
        options.onStatus?.(String((parseLossless(data) as { reason?: string }).reason ?? ""));
        return null;
      }
      if (event !== "run") return null; // `declared`, the stream's first word
      const r = parseLossless(data) as Raw;
      return {
        runId: r.run_id, schedule: r.schedule, slot: r.slot, kind: r.kind, firstSlot: r.first_slot,
        slotStartMs: r.slot_start_ms, operationId: r.operation_id,
      };
    }, { refusal, signal: options.signal });
    for await (const run of events) {
      if (run) yield run;
    }
  }

  // ── Providing an MCP tool (#974) ────────────────────────────────────────────

  /**
   * Provide the MCP tool `name` from this process, for as long as you read the calls (#974). The connected node
   * registers `tools/{name}/{node}` and serves the tool itself, and hands you each call its own `/mcp` admitted as a
   * {@link ToolCall}. **Callable only through the connected node's gateway**: other nodes' gateways do not list or
   * call it, and the node refuses a member's direct `mcp.invoke` of it. Answer each with {@link respondTool}. Ending
   * the iteration (or `signal`) closes the stream: the node withdraws the tool, and a call you were handed and had not
   * answered is answered an error. When the node ends the stream the iteration throws {@link ToolWithdrawnError} naming
   * why: a new `serveTool` of the name by the same principal took it over (a reconnect), a newer registration on the
   * node superseded it, the node is shutting down, or the connection closed. Reconnect by calling `serveTool` again.
   *
   * `schema` is the tool's MCP `inputSchema` (default `{"type": "object"}`); `description` is listed with it, and may
   * not differ from a `description` in the schema. `stopsOnCancel` declares that you stop a call's work when it is
   * cancelled (`call.cancelled`); only such a tool is handed a call under a cancellable rule. Calls come one at a time:
   * the next is handed out once you answer this one; the node stops waiting 25 s after its gateway dispatched the call
   * (five sixths of the dispatcher's wait). A malformed event throws {@link ToolProtocolError}.
   * Scope `mcp:provide`. A name another node provides, or another principal holds on the node, throws
   * {@link ToolNameHeldError}; your own open of the name still being made {@link ToolNameSettlingError} (retry); any
   * other refusal (a cap: 16 streams per principal, 256 per node, 60 opens a minute) {@link ToolProvideRefusedError} or,
   * for a missing scope, {@link ToolProvideForbiddenError}.
   */
  async *serveTool(
    name: string,
    options: { schema?: Record<string, unknown>; description?: string; stopsOnCancel?: boolean; signal?: AbortSignal } = {},
  ): AsyncGenerator<ToolCall> {
    const request: Record<string, unknown> = { name, schema: options.schema ?? { type: "object" } };
    if (options.description !== undefined) request.description = options.description;
    if (options.stopsOnCancel) request.stops_on_cancel = true;
    const url = this._sseUrl("/gateway/mcp/provide");
    type Raw = { call_id: string; tool: string; principal: string; carried_mandate?: unknown; arguments?: unknown };
    // Only the call in hand can still be cancelled: the node hands out the next once it has ended.
    let held: ToolCall | undefined;
    const target = {
      url, base: this.base, method: "POST", body: stringifyLossless(request),
      headers: { "content-type": "application/json", ...this.auth },
    };
    type Withdrawn = { withdrawn: string; message: string };
    type Malformed = { malformed: string; message: string };
    // Set once the node answered 2xx: a read error after it is the stream's end, before it the request's own error.
    let opened = false;
    // `sseStream` skips an event whose mapper throws; a provide stream fails fast instead (#974's fifth review, M3), so
    // the mapper returns what it could not read, and the loop below throws it as `ToolProtocolError`.
    const object = (data: string): [Record<string, unknown>, null] | [null, string] => {
      let v: unknown;
      try { v = parseLossless(data); } catch (e) { return [null, `not JSON: ${String(e)}`]; }
      if (typeof v !== "object" || v === null || Array.isArray(v)) return [null, "not a JSON object"];
      return [v as Record<string, unknown>, null];
    };
    const events = sseStream<ToolCall | Withdrawn | Malformed | null>(target, (data, event) => {
      if (event !== "withdrawn" && event !== "cancel" && event !== "call") return null; // `provided`, the first word
      const [d, why] = object(data);
      if (d === null) return { malformed: event, message: why };
      if (event === "withdrawn") {
        return { withdrawn: String(d.reason ?? "withdrawn"), message: String(d.message ?? "") };
      }
      if (event === "cancel") {
        if (held && held.callId === d.call_id) {
          held.cancelled = true;
          held.cancelReason = d.reason === undefined ? undefined : String(d.reason);
          held = undefined;
        }
        return null;
      }
      for (const field of ["call_id", "tool", "principal"]) {
        if (typeof d[field] !== "string") return { malformed: "call", message: `the event has no string \`${field}\`` };
      }
      const r = d as unknown as Raw;
      held = {
        callId: r.call_id, tool: r.tool, principal: r.principal,
        carriedMandate: (r.carried_mandate ?? null) as Record<string, unknown> | null,
        arguments: r.arguments, cancelled: false,
      };
      return held;
    }, { refusal: provideRefusal, signal: options.signal, onOpen: () => { opened = true; } });
    const iterator = events[Symbol.asyncIterator]();
    for (;;) {
      let step: IteratorResult<ToolCall | Withdrawn | Malformed | null>;
      try {
        step = await iterator.next();
      } catch (e) {
        // A refusal or a failed request before the stream opened is the caller's own error; a read that breaks after
        // it — even before the first event — is the stream's end. (A malformed event never throws from the mapper: it
        // arrives as `Malformed` below, so no parse error is relabelled here.)
        if (!opened || options.signal?.aborted) throw e;
        throw new ToolWithdrawnError("stream_ended", `the connection broke: ${String(e)}`, e);
      }
      if (step.done) break;
      const item = step.value;
      if (item && "malformed" in item) throw new ToolProtocolError(item.malformed, item.message);
      if (item && "withdrawn" in item) throw new ToolWithdrawnError(item.withdrawn, item.message);
      if (item) yield item;
    }
    if (!options.signal?.aborted) {
      throw new ToolWithdrawnError("stream_ended", "the stream ended without a `withdrawn` event: the connection closed");
    }
  }

  /**
   * Answer a call {@link serveTool} handed you: `result` (any JSON value) is the caller's `tools/call` result; with
   * `error` set, that is its JSON-RPC error instead. Throws {@link UnknownToolCallError} for a call already answered,
   * cancelled, or whose stream ended, and {@link ToolProvideForbiddenError} for one handed to another principal's
   * stream.
   */
  async respondTool(call: ToolCall, result?: unknown, error?: string): Promise<void> {
    const body = error !== undefined ? { call_id: call.callId, error } : { call_id: call.callId, result: result ?? null };
    const resp = await nodeFetch(this.base, "/gateway/mcp/provide/respond", {
      method: "POST",
      headers: { "content-type": "application/json", ...this.auth },
      body: stringifyLossless(body),
      signal: AbortSignal.timeout(this.timeout),
    });
    if (resp.ok) return;
    const text = await resp.text().catch(() => "");
    let parsed: unknown = undefined;
    try { parsed = JSON.parse(text); } catch { parsed = undefined; }
    const b = (parsed ?? {}) as { error?: string; detail?: string };
    if (resp.status === 404 && b.error === "unknown_call") {
      throw new UnknownToolCallError(call.callId, String(b.detail ?? "unknown_call"));
    }
    throw provideRefusal(resp.status, parsed) ?? new Error(`POST /gateway/mcp/provide/respond: ${resp.status} ${text}`);
  }

  /**
   * The last run of **your own** schedule `id`, as the connected node has it: one entry per node that has held
   * it (`GET /gateway/schedules/last`, scope `schedule:run`), empty before the first acknowledged run. The id is
   * the one you declared; the gateway reads the entries of your principal's schedule and no other. The raw KV
   * routes refuse `sched/`, so this is the read.
   */
  async scheduleLast(id: string): Promise<ScheduleLast[]> {
    const data = await this._get("/gateway/schedules/last", { id }) as {
      last?: Array<{ node: string; slot: number | string; period_ms: number | string; phase_ms: number | string }>;
    };
    return (data.last ?? []).map((e) => ({
      node: e.node, slot: Number(e.slot), periodMs: Number(e.period_ms), phaseMs: Number(e.phase_ms),
    }));
  }

  /**
   * Answer a run {@link scheduleRuns} handed you: no `error`, the slot is run; an `error`, the work failed (an on-time
   * slot is retried at the next tick). Throws {@link UnservedRunError} for a run not handed to this principal, answered
   * already, or ended without an answer.
   */
  async scheduleAck(run: ScheduleRun, error?: string): Promise<void> {
    try {
      await this._post("/gateway/schedules/ack", error === undefined ? { run_id: run.runId, ok: true } : { run_id: run.runId, ok: false, error });
    } catch (e) {
      if (e instanceof Error && / 403 /.test(e.message) && e.message.includes("unserved_run")) {
        throw new UnservedRunError(run.runId, e.message);
      }
      throw e;
    }
  }

  /**
   * Run `work` for each run of a schedule, answering each: resolved, the slot is run; thrown, the work failed. Returns
   * when the stream ends or `signal` aborts. An answer that does not land — refused (`UnservedRunError`: the run ended
   * past its period) or lost to the network — is a missed run, not the end of the schedule: the node did not record
   * the slot and decides it as not yet run, and this keeps reading. `onAckError` is told of each. See
   * {@link scheduleRuns}.
   */
  async runSchedule(
    decl: ScheduleDeclaration,
    work: (run: ScheduleRun) => Promise<void> | void,
    options: { signal?: AbortSignal; onStatus?: (reason: string) => void; onAckError?: (run: ScheduleRun, error: unknown) => void } = {},
  ): Promise<void> {
    for await (const run of this.scheduleRuns(decl, options)) {
      let failure: string | undefined;
      try {
        await work(run);
      } catch (e) {
        failure = e instanceof Error ? e.message : String(e);
      }
      try {
        await this.scheduleAck(run, failure);
      } catch (e) {
        options.onAckError?.(run, e);
      }
    }
  }

  /**
   * Fan-out RPC to multiple targets; waits for at least `minOk` replies.
   * Throws `TimeoutError` if the threshold is not met.
   *
   * `minOk` defaults to **1** — the gateway's own default and the Python SDK's: the call returns at the
   * first reply and the other targets are cancelled. Pass `minOk: targets.length` to wait for every
   * target. `timeoutSecs` defaults to 10, the gateway's. Before 0.2.4 this SDK alone defaulted to every
   * target and 5 s.
   */
  async scatterGather(
    targets: string[],
    method: string,
    payload: Buffer | Uint8Array = Buffer.alloc(0),
    options: { minOk?: number; timeoutSecs?: number } = {},
  ): Promise<Array<{ sender: string; result: Buffer }>> {
    const data = await this._post("/gateway/scatter", {
      targets,
      // `gw_scatter` reads `method`; this sent `kind`, and every call was refused 400 (sweep 2026-10-06).
      method,
      payload_b64: b64(payload),
      min_ok: options.minOk ?? 1,
      // Whole seconds: the gateway reads `as_u64()`, and a fraction became its 10 s default silently.
      timeout_secs: wholeSeconds(options.timeoutSecs ?? 10),
    }) as { ok: boolean; replies?: Array<{ sender: string; result_b64: string }>; error?: string };
    if (!data.ok) throw Object.assign(new Error("scatter_gather timeout"), { name: "TimeoutError" });
    return (data.replies ?? []).map((r) => ({
      sender: r.sender,
      result: fromb64(r.result_b64),
    }));
  }

  // ── Mailbox ───────────────────────────────────────────────────────────────

  /**
   * Delivers a mailbox event to `target`'s mailbox.
   * At-least-once within TTL; gossiped to all peers. `causal` rides in `_meta` (adopter-surface Y11), read only when
   * an exposure rule on the node selects `mailbox.deliver`.
   */
  async deliverEvent(
    target: string,
    kind: string,
    payload: Buffer | Uint8Array = Buffer.alloc(0),
    causal?: CausalOptions,
  ): Promise<void> {
    await this._post("/gateway/mailbox/deliver", withCausal({
      target,
      kind,
      payload_b64: b64(payload),
    }, causal));
  }

  /**
   * Streams events of `kind` addressed to this node.
   * Events are delivered in HLC-causal order and tombstoned on delivery.
   */
  async *mailbox(kind: string, options: { signal?: AbortSignal } = {}): AsyncGenerator<MailboxEvent> {
    const url = this._sseUrl(`/gateway/mailbox/${pathSegment(kind)}`);
    yield* sseStream<MailboxEvent>({ url, base: this.base, headers: this.auth }, (data) => {
      const raw = parseLossless(data) as {
        kind: string; sender: string; payload_b64: string;
      };
      return {
        kind: raw.kind,
        sender: raw.sender,
        payload: fromb64(raw.payload_b64),
      };
    }, { refusal: protectedKindRefusal(kind), signal: options.signal });
  }

  // ── Consistency & Ordering Overlay ────────────────────────────────────────

  /**
   * Ballot-serialized (consensus-durable) write: runs a consensus round before writing.
   * Concurrent writes to the same key are totally ordered by ballot number.
   * `consistentGet` is a local read and may lag by up to one anti-entropy round.
   * Resolves to a {@link CommitResult} — `.localDurability` says what the commit
   * established on the gateway node's own disk.
   * Rejects if the commit itself failed.
   */
  async consistentSet(key: string, value: Buffer | Uint8Array): Promise<CommitResult> {
    const data = await this._post("/gateway/overlay/consistent/set", {
      key,
      value_b64: b64(value),
    }, { key }, this.consensusTimeout) as { local_durability?: string; local_durability_error?: string; local_durability_detail?: string };
    return commitResult(data);
  }

  /** Read latest ballot-committed value visible to this node (local, eventually consistent). */
  async consistentGet(key: string): Promise<Buffer | null> {
    return found("/gateway/overlay/consistent/get", await this._get("/gateway/overlay/consistent/get", { key }, { key }));
  }

  /**
   * Acquires a named cluster lock via consensus.
   * Returns a `LockGuard`; use `await using` or call `.release()`.
   */
  async distributedLock(
    name: string,
    options: { ttlSecs?: number } = {},
  ): Promise<LockGuard> {
    const data = await this._post("/gateway/overlay/lock/acquire", {
      name,
      ttl_secs: wholeSeconds(options.ttlSecs ?? 30, 1, "ttlSecs"),
    }, {}, this.consensusTimeout) as { guard_id: string; token: string };
    const guardId = data.guard_id;
    return new LockGuard(guardId, toBigInt(data.token), async () => {
      await this._delete(`/gateway/overlay/lock/${pathSegment(guardId)}`);
    });
  }

  /**
   * One-shot leader election for `group`.
   * Returns the elected node's `"ip:port"` string.
   */
  async electLeader(group: string): Promise<string> {
    const data = await this._post("/gateway/overlay/elect", { group }, {}, this.consensusTimeout) as { leader: string };
    return data.leader;
  }

  /**
   * Elects a leader for `group`, as {@link electLeader}, and says **until when**: a {@link Leadership}. `ttlSecs` is the
   * lease asked for (30 when omitted; 1–3600), and calling again renews it. The lease that was decided can have begun with
   * an earlier call, so act as the leader until `deadline`, and not for `ttlSecs`.
   * Rejects when the gateway does not say when the lease ends (older than 3.0.0). The election was held all the same, and the
   * gateway's node may lead until its lease ends.
   */
  async electLeaderReceipt(group: string, options: { ttlSecs?: number } = {}): Promise<Leadership> {
    const sent = performance.now();
    const data = await this._post("/gateway/overlay/elect", {
      group,
      ...(options.ttlSecs === undefined ? {} : { ttl_secs: wholeSeconds(options.ttlSecs, 1, "ttlSecs") }),
    }, {}, this.consensusTimeout) as {
      leader: string; epoch: string; basis: "decided" | "observed"; expires_at_ms: number | null; lease_ends_in_ms?: number | null;
    };
    const ends = data.lease_ends_in_ms;
    // Absent is not permanent: a gateway that does not say is not read as "for ever".
    if (ends === undefined) {
      throw new Error("the gateway did not say when the leadership ends (older than 3.0.0); its node may have become the leader "
        + "all the same, for 30 s or the ttlSecs asked for: use electLeader");
    }
    return new Leadership(data.leader, toBigInt(data.epoch), data.basis, data.expires_at_ms, ends === null ? null : sent + ends);
  }

  /**
   * Proposes `value` for `slot` requiring independent quorum from each group.
   *
   * Commits only when **all** specified groups individually reach their
   * `quorum` fraction. A single ballot round — no partial commitment possible.
   *
   * @param slot   - Consensus slot name (namespaced by the caller).
   * @param value  - Payload bytes to commit.
   * @param groups - Per-group quorum requirements.
   * @returns a {@link CommitResult} (`.localDurability` — on the gateway node's own disk).
   * @throws {@link ProtectedSlotError} for a slot in a family a component or one of the substrate's own verbs
   *   proposes in (`cn/`, `clog/`, `electorate/`, `ae-seat/`, `lock/`, `leader/`, `consistent/`):
   *   the gateway's `403 protected_slot`, whose message names the route to use (0.2.10).
   *
   * @example
   * ```ts
   * await agent.crossGroupPropose("pipeline/config", Buffer.from("v2"), [
   *   { group: "llm-workers", quorum: 0.5, veto: false },
   *   { group: "compliance",  quorum: 0.5, veto: true  },
   * ]);
   * ```
   */
  async crossGroupPropose(
    slot: string,
    value: Buffer | Uint8Array,
    groups: Array<{ group: string; quorum?: number; veto?: boolean }>,
  ): Promise<CommitResult> {
    const data = await this._post("/gateway/consensus/cross_group_propose", {
      slot,
      value_b64: b64(value),
      groups: groups.map((g) => ({
        group:  g.group,
        quorum: g.quorum ?? 0.5,
        veto:   g.veto   ?? false,
      })),
    }, { slot }, this.consensusTimeout) as { local_durability?: string; local_durability_error?: string; local_durability_detail?: string };
    return commitResult(data);
  }

  /**
   * Appends `value` to the named log stream.
   * Returns the entry's HLC timestamp — a bound for `scanLog` and an inclusive floor for `subscribeLog`,
   * not a resume token (entries can share a stamp; a live subscription can yield a lower one later).
   */
  async append(stream: string, value: Buffer | Uint8Array = Buffer.alloc(0)): Promise<bigint> {
    const data = await this._post("/gateway/overlay/log/append", {
      stream,
      value_b64: b64(value),
    }, { stream }) as { hlc: number | string };
    return toBigInt(data.hlc);
  }

  /**
   * Range scan over a log stream. Returns `LogEntry[]` sorted by HLC.
   * Throws `ProtectedStreamError` for a stream under `cn/`, `wiki/` or `reason/`.
   */
  async scanLog(
    stream: string,
    options: { fromHlc?: bigint; toHlc?: bigint } = {},
  ): Promise<LogEntry[]> {
    // The gateway reads `from` / `to` (inclusive / exclusive) and answers a bare array. This sent
    // `from_hlc` / `to_hlc`, which the gateway ignored, and mapped `data.entries` over the array.
    const params: Record<string, string> = { stream };
    if (options.fromHlc !== undefined) params.from = options.fromHlc.toString();
    if (options.toHlc !== undefined) params.to = options.toHlc.toString();
    const data = await this._get("/gateway/overlay/log/scan", params, { stream }) as Array<{
      hlc: number | string; value_b64: string;
    }>;
    return data.map((e) => ({
      hlc: toBigInt(e.hlc),
      value: fromb64(e.value_b64),
    }));
  }

  /** Tombstones all entries with `hlc < beforeHlc`. Gossips tombstones to peers. */
  async compactLog(stream: string, beforeHlc: bigint): Promise<void> {
    // A JSON integer, as the gateway's `u64` requires; a string was refused with 422.
    await this._post("/gateway/overlay/log/compact", {
      stream,
      before_hlc: beforeHlc,
    }, { stream });
  }

  /**
   * Live SSE subscription. Yields every entry with `hlc >= sinceHlc` (inclusive) once, then each new
   * one as it arrives — including one that arrives late (a peer's entry at the same stamp, or one stamped
   * below the last yielded), so stamps are not always increasing. `sinceHlc` is a floor, not a resume
   * token: to resume, pass the **highest** `entry.hlc` you handled — not the most recent, which can be
   * lower, and not `+ 1n`, which skips a late sibling at that stamp — and expect that stamp's entries
   * again. An entry stamped below `sinceHlc` is not yielded, so one that was still in flight when the
   * stream dropped is lost to the resumed stream: a lossless resume reads the gap with `scanLog` first
   * and drops what it has handled.
   * Throws `ProtectedStreamError` for a stream under `cn/`, `wiki/` or `reason/`, before any entry.
   */
  async *subscribeLog(stream: string, options: { sinceHlc?: bigint; signal?: AbortSignal } = {}): AsyncGenerator<LogEntry> {
    const params: Record<string, string> = { stream };
    // `since`, as the gateway reads it; `since_hlc` was ignored and every resume replayed from 0.
    if (options.sinceHlc !== undefined) params.since = options.sinceHlc.toString();
    const url = this._sseUrl("/gateway/overlay/log/subscribe", params);
    yield* sseStream<LogEntry>({ url, base: this.base, headers: this.auth }, (data) => {
      const raw = parseLossless(data) as { hlc: number | string; value_b64: string };
      return { hlc: toBigInt(raw.hlc), value: fromb64(raw.value_b64) };
    }, { refusal: streamRefusal(stream), signal: options.signal });
  }

  /**
   * Consumer-group subscription: at most one consumer per group processes an
   * entry at a time. The offset is persisted in the gossip KV.
   *
   * **The generator ends, without an error, when the consumer's lease does**: a renewal that did not come through in time, a
   * lost claim, a node that shuts down. A worker that is to go on subscribes again:
   *
   * ```ts
   * for (;;) {
   *   const entries = agent.subscribeLogGroup("events", "workers");
   *   try {
   *     for (;;) {
   *       let next;
   *       try {
   *         next = await entries.next();
   *       } catch (e) {
   *         if ((e as Error).name === "TypeError") break; // fetch's, for a connection that failed; a refusal goes out
   *         throw e;
   *       }
   *       if (next.done) break;
   *       await handle(next.value); // outside the try: its errors go out
   *     }
   *   } finally {
   *     await entries.return(undefined);
   *   }
   *   await new Promise((r) => setTimeout(r, 1000));
   * }
   * ```
   *
   * For up to 30 s after a renewal was cut off, nobody may hold the claim, and no entry is delivered. The position moves when
   * the gateway hands an entry to the connection: one lost on the way here is not sent again, and neither is the one in hand when
   * the handler throws. A client that vanishes without closing its connection holds the claim until the gateway's system gives the
   * connection up, on Linux about 15 minutes by default.
   * Throws `ProtectedStreamError` for a stream under `cn/`, `wiki/` or `reason/`, before the claim is contended for.
   */
  async *subscribeLogGroup(stream: string, group: string, options: { signal?: AbortSignal } = {}): AsyncGenerator<LogEntry> {
    const url = this._sseUrl("/gateway/overlay/log/group/subscribe", { stream, group });
    yield* sseStream<LogEntry>({ url, base: this.base, headers: this.auth }, (data) => {
      const raw = parseLossless(data) as { hlc: number | string; value_b64: string };
      return { hlc: toBigInt(raw.hlc), value: fromb64(raw.value_b64) };
    }, { refusal: streamRefusal(stream), signal: options.signal });
  }

  /**
   * Sends `payload` to `target` and waits for an explicit application-level ACK.
   * Returns `"acknowledged"` or `"timeout"`; a refusal (an unknown target, a protected kind, a
   * malformed request) is thrown, never reported as a timeout.
   *
   * `timeoutSecs` is whole seconds: a fraction is rounded **up**, and the gateway clamps to 1–300.
   * `options.correlation` and `options.parent` ride in `_meta` (adopter-surface Y11), read only when an exposure rule
   * on the node selects `overlay.emit_reliable`.
   */
  async emitReliable(
    target: string,
    kind: string,
    payload: Buffer | Uint8Array = Buffer.alloc(0),
    options: { timeoutSecs?: number } & CausalOptions = {},
  ): Promise<"acknowledged" | "timeout"> {
    const data = await this._post("/gateway/overlay/emit_reliable", withCausal({
      target,
      kind,
      payload_b64: b64(payload),
      timeout_secs: wholeSeconds(options.timeoutSecs ?? 5),
    }, options)) as { ack?: "acknowledged" | "timeout" };
    // The gateway answers `{"ack": …}`; this read `status`, which is never sent.
    if (data.ack !== "acknowledged" && data.ack !== "timeout") {
      throw new Error(`emit_reliable: unexpected reply ${JSON.stringify(data)}`);
    }
    return data.ack;
  }

  // ── Cluster sharding ────────────────────────────────────────────────────

  /**
   * Returns the consistent-hash owner node-id for `key` among providers of `ns/name`.
   * Throws when no providers match the filter.
   */
  async shardFor(ns: string, name: string, key: string): Promise<string> {
    const resp = await nodeFetch(
      this.base,
      `/gateway/shard/${pathSegment(ns)}/${pathSegment(name)}?key=${encodeURIComponent(key)}`,
      // The agent's request timeout, as every other verb has it (ER27: this one had none).
      { headers: this.auth, signal: AbortSignal.timeout(this.timeout) },
    );
    if (resp.status === 404) throw new Error(`no providers for ${ns}/${name}`);
    if (!resp.ok) throw new Error(`shardFor failed: ${resp.status}`);
    const data = (await readJson(resp)) as { owner: string };
    return data.owner;
  }

  /**
   * Emits `kind` signal to the consistent-hash owner for `key` among providers of `ns/name`.
   * Returns the owner node-id string. Throws when no providers match the filter. `causal` rides in `_meta`
   * (adopter-surface Y11), read only when an exposure rule on the node selects `shard.emit`.
   */
  async emitSharded(
    kind: string,
    ns: string,
    name: string,
    key: string,
    payload: Buffer | Uint8Array = Buffer.alloc(0),
    causal?: CausalOptions,
  ): Promise<string> {
    const data = await this._post("/gateway/shard/emit", withCausal({
      kind,
      ns,
      name,
      shard_key:   key,
      payload_b64: b64(payload),
    }, causal)) as { ok: boolean; owner?: string; error?: string };
    if (!data.ok) throw new Error(data.error ?? "no providers");
    return data.owner!;
  }
}

/**
 * The most requests the node hands a declaring serve stream before the stream ends one (`readAhead`): the depth of
 * the node's own channel for the stream. The node enforces it; the SDK only asks for it.
 */
const READ_AHEAD = 256;

/** How many handed-out requests a serve stream remembers so a `cancel` event finds its request. */
const HANDED_KEPT = 4096;

/** The requests whose own stream received a `cancel` event for them: the only ones `rpcConfirmStopped` confirms. */
const CANCEL_RECEIVED = new WeakSet<RpcRequest>();
