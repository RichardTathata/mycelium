/** An admitted signal delivered to a local handler. */
export interface Signal {
  kind: string;
  sender: string;
  /** Raw payload bytes. */
  payload: Buffer;
  /** Random 64-bit nonce used for deduplication. */
  nonce: bigint;
}

/** A single entry in an ordered log stream. */
export interface LogEntry {
  /** HLC timestamp — a bound for range scans and an inclusive floor for `subscribeLog`, not a resume token
   * (entries can share a stamp; a live subscription can yield a lower one after a higher). */
  hlc: bigint;
  value: Buffer;
}

/** An incoming RPC request. Call `rpc_respond` to complete the round-trip. */
export interface RpcRequest {
  kind: string;
  /** Hex-encoded 8-byte correlation nonce. */
  nonceHex: string;
  sender: string;
  payload: Buffer;
  /**
   * Present when a *gateway* dispatched the call for one of its HTTP/SDK clients (core v3
   * item 7): the client's resolved principal (`oidc:…` / `token:#i` / `token:legacy` /
   * `anonymous`), the gateway node (`via`), the scopes granted for the request, and whether
   * the node verified the gateway's signature. Absent for a direct in-mesh call, where
   * `sender` *is* the principal. A request whose context failed verification is never delivered.
   */
  caller?: GatewayCaller;
  /**
   * Aborted when the node stops waiting for this call — its authority lapsed: the caller's mandate, or the gateway
   * cancelled the call (identity-and-lifecycle I4). The node has then answered the caller `cancelled` and discards a
   * later `rpcRespond`. A subscriber that declared `stopsOnCancel` promised to stop the work when it aborts, and
   * confirms with `rpcConfirmStopped`. Set on every request `rpcServe` yields.
   */
  signal?: AbortSignal;
  /** The serve stream this request went out on, as the node named it; sent back on `rpcRespond` and `rpcConfirmStopped`. */
  stream?: string;
}

/**
 * A `[[schedule]]` declared through the gateway (adopter-surface Y12): one holder per slot among the nodes that run
 * it and match `holders`, a slot `(now − phase) / period` counted from the Unix epoch, a missed run decided by
 * `onMissed`. The node the client is connected to stands in the holder band for it.
 */
export interface ScheduleDeclaration {
  /** One key segment (`[A-Za-z0-9._-]+`), the same id everywhere it is declared. */
  id: string;
  /** Whole seconds, `1..=604800`. */
  periodSecs: number;
  /** Whole seconds, `0..periodSecs`. Default 0. */
  phaseSecs?: number;
  /** What the holder does about slots no one ran. Default `skip`. */
  onMissed?: "skip" | "run_late" | "run_once";
  /** The holder band: a node advertising a capability this names may hold the schedule. */
  holders: { ns: string; name: string };
}

/** One run of a schedule, handed to the client by `scheduleRuns` (adopter-surface Y12). */
/** One node's record of a schedule's last run, as `scheduleLast` returns it. */
export interface ScheduleLast {
  /** The node that ran the slot. */
  node: string;
  /** The newest slot that node recorded as run. */
  slot: number;
  /** The period and phase the slot was counted under. */
  periodMs: number;
  phaseMs: number;
}

/**
 * One call of a tool this agent provides, handed over by `serveTool` (#974). It came in through the connected node's own
 * gateway. Through `/mcp`: the `mcp:invoke` scope in a `compliance` build whose gateway
 * authenticates (without `compliance` no scope is checked); in a `tls` build the client's
 * signature when the client signed, and the evaluator's preflight and grants when an evaluator is attached; then the
 * node verified the caller context (signed only when it has a TLS identity), and ran provider enforcement when it is
 * on. An embedder's own gateway route runs only its own checks. Which of these ran depends on how the node is configured: authorise inside the tool what
 * your configuration does not.
 */
export interface ToolCall {
  /** Answer it with `respondTool`; only the principal whose stream it was handed to can. */
  callId: string;
  tool: string;
  /** Who is calling. */
  principal: string;
  /** The mandate the call carried, or `null` — carried, and already verified where enforcement is on. */
  carriedMandate: Record<string, unknown> | null;
  /** The arguments the call was decided on. */
  arguments: unknown;
  /**
   * Set when the stream delivers a `cancel` event for this call: the node stopped waiting for it (`cancelReason`
   * `cancelled` — by its caller, or its authority lapsed or was revoked; `timed_out`; `shutting_down`). The event is
   * read while the iteration is waiting for the next call: run a call's work concurrently and check this to stop it.
   */
  cancelled: boolean;
  cancelReason?: string;
}

export interface ScheduleRun {
  /** Answer it with `scheduleAck`; only the principal it was handed to can. */
  runId: string;
  schedule: string;
  /** The slot this run is for; for a `for_gap` run, the gap's newest slot. */
  slot: number;
  /** `on_time` — the slot due now; `late` — a missed slot under `run_late`; `for_gap` — one run for a gap under `run_once`. */
  kind: "on_time" | "late" | "for_gap";
  /** The first slot this run stands for: `slot`, or the gap's oldest. */
  firstSlot: number;
  /** When the slot started, Unix ms. */
  slotStartMs: number;
  /**
   * The run's idempotency key, `sched/{id}~{principal}/{slot}` (the schedule scoped by this client's principal, Y12): carry it on every effect the run causes, with content that depends
   * on the run alone, so two holders running one slot (a partition) make one effect at a destination that deduplicates.
   */
  operationId: string;
}

/** The verified caller context behind a gateway-dispatched RPC (core v3 item 7). */
export interface GatewayCaller {
  principal: string;
  via: string;
  scopes: string[];
  attested: boolean;
}

/** A mailbox event delivered to this node. */
export interface MailboxEvent {
  kind: string;
  sender: string;
  payload: Buffer;
}

/** Demand pressure for a capability. */
export interface DemandStatus {
  ns: string;
  name: string;
  providers: number;
  requirers: number;
  demandPressure: number;
}

/** Held while a distributed lock is acquired. Use as async context manager. */
/**
 * Outcome of a consensus-backed write (`consistentSet`, `crossGroupPropose`). The commit is
 * cluster-wide — the call resolves only after quorum, and rejects on a failed commit.
 *
 * `localDurability` says what the commit established on **the gateway node's own disk**, in the
 * names the Rust `LocalDurability` uses ({@link LocalDurability}). `"not_configured"` (no
 * persistence on that node: nothing was promised) and `"failed"` (committed and applied, durability
 * there not established; `localDurabilityError` says why, and a run of them is a disk fault on the
 * node you are talking to) are different answers, and `"unknown"` a third: that node's log had not
 * answered when the commit stopped waiting for it, so it is neither (`localDurabilityDetail` says
 * which wait ran out); only `"on_disk"` establishes durability. All
 * fields are `null` when the gateway did not say (older than v2.8.0).
 *
 * There is no `persisted` field (removed for gateway 3.0.0): it was `true` both for *on disk* and
 * for *nothing was promised*. In plain JavaScript a leftover `result.persisted` reads `undefined`.
 */
export interface CommitResult {
  localDurability: LocalDurability | null;
  localDurabilityError: string | null;
  /** Why durability is `"unknown"`; `null` for every other state. */
  localDurabilityDetail: string | null;
}

/**
 * The receipt `set()` resolves to (zero-gaps Z7): what `POST /gateway/kv` has answered since
 * v2.16.0 — rung 1 (applied on the gateway node) always, rung 2 as `localDurability` with the same
 * names `CommitResult` uses. Every field is `null` on a gateway that predates v2.16.0.
 */
export interface KvReceipt {
  operationId: string | null;
  localDurability: LocalDurability | null;
  localDurabilityError: string | null;
  /** Why durability is `"unknown"`; `null` for every other state. */
  localDurabilityDetail: string | null;
  /** The causal fields the write carried, echoed by the gateway (adopter-surface X4); `null` when none was sent. */
  correlation: string | null;
  parent: string | null;
}

/** The causal fields a write may carry (adopter-surface X4): the run's id and the parent record's hash. */
export interface CausalOptions {
  correlation?: string;
  parent?: string;
}

/**
 * The local-durability rung, as the gateway names it: `"on_disk"` (the forced fdatasync
 * returned — the one state that establishes durability) · `"buffered"` (accepted by the WAL, not
 * yet synced; never produced by a consensus commit, which forces the sync) · `"not_configured"`
 * (no persistence on that node: nothing promised, nothing claimed) · `"failed"` (not
 * established; see `localDurabilityError`) · `"unknown"` (the log had not answered when the write
 * stopped waiting for it: neither durable nor failed; see `localDurabilityDetail`). A newer gateway may add a name; it arrives as a
 * string rather than being dropped.
 */
export type LocalDurability = "on_disk" | "buffered" | "not_configured" | "failed" | "unknown" | (string & {});

/**
 * Who leads a group, and **until when** (`electLeaderReceipt`; the Rust `Leadership`).
 *
 * `deadline` is on this process's `performance.now()` clock: when a leader must have stopped, or renewed. It is counted from
 * the moment the request was sent, so it is not past the lease's end, however long the answer took. The two exceptions: the
 * gateway node's clock was set back while it answered, and this machine slept since, which stops the monotonic clock on most
 * systems. The end on the wall clock of the node that answered is `expiresAtMs`. Both are `null` for a permanent leadership.
 */
export class Leadership {
  constructor(
    /** The leader's `"ip:port"`. */
    readonly leader: string,
    /** The fencing token: have the resource refuse a lower one. */
    readonly epoch: bigint,
    /** `"decided"`: the gateway's node counted a quorum's votes for itself. `"observed"`: it reads who leads. */
    readonly basis: "decided" | "observed",
    readonly expiresAtMs: number | null,
    readonly deadline: number | null,
  ) {}

  /** What is left until `deadline`, never below 0; `Infinity` for a permanent leadership. */
  msLeft(): number {
    return this.deadline === null ? Infinity : Math.max(0, this.deadline - performance.now());
  }

  /** Whether `deadline` has passed. */
  isOver(): boolean {
    return this.msLeft() === 0;
  }
}

export class LockGuard {
  /** Opaque guard ID used to release via HTTP. */
  readonly guardId: string;
  /** Monotonic fencing token (consensus ballot). */
  readonly token: bigint;

  private readonly _release: () => Promise<void>;

  constructor(guardId: string, token: bigint, release: () => Promise<void>) {
    this.guardId = guardId;
    this.token = token;
    this._release = release;
  }

  /** Releases the lock. */
  async release(): Promise<void> {
    return this._release();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    return this._release();
  }
}

/** Held while a capability advertisement is live. Drop to retract. */
export class CapabilityHandle {
  /** Opaque handle ID used to retract via HTTP. */
  readonly handleId: string;
  private readonly _drop: () => Promise<void>;
  private readonly _heartbeat?: () => Promise<void>;

  constructor(
    handleId: string,
    drop: () => Promise<void>,
    heartbeat?: () => Promise<void>,
  ) {
    this.handleId = handleId;
    this._drop = drop;
    this._heartbeat = heartbeat;
  }

  /** Retracts (tombstones) the capability. */
  async drop(): Promise<void> {
    return this._drop();
  }

  /**
   * Renews the lease on an advertisement made with `leaseSecs`. Must be
   * called within every `leaseSecs` window or the node retracts the advert.
   * Throws if the advertisement was made without a lease.
   */
  async heartbeat(): Promise<void> {
    if (!this._heartbeat) {
      throw new Error(
        "capability advertised without leaseSecs — no lease to renew",
      );
    }
    return this._heartbeat();
  }

  async [Symbol.asyncDispose](): Promise<void> {
    return this._drop();
  }
}

/** One handle for a whole unit file's declarations (`MyceliumAgent.declareUnits`, design-time-tooling.md Q2): `drop()` retracts them all. */
export class UnitHandle extends CapabilityHandle {
  readonly principal: string | null;
  readonly declared: { capabilities: number; requirements: number; groups: number };
  /** Sections accepted as declarations but not enforced at runtime (`[[lane]]`, `[[mandate]]`, `[[rule]]`). */
  readonly notEnforced: string[];

  constructor(
    handleId: string,
    drop: () => Promise<void>,
    heartbeat: (() => Promise<void>) | undefined,
    principal: string | null,
    declared: { capabilities: number; requirements: number; groups: number },
    notEnforced: string[],
  ) {
    super(handleId, drop, heartbeat);
    this.principal = principal;
    this.declared = declared;
    this.notEnforced = notEnforced;
  }
}
