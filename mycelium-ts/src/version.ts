import { authHeaders } from "./auth";

/** This package's version, as `package.json` has it. */
export const VERSION = "1.0.0";

/** The generation of the HTTP API this SDK speaks: what `GET /health` of a node answers as `api`. */
export const API = 3;

/** How long the look at `/health` may take, in milliseconds. */
const LOOK_MS = 5_000;

/**
 * The node speaks another generation of the HTTP API than this SDK. **Nothing was sent** but the question.
 *
 * `nodeVersion` is what the node said: its version (`"2.46.0"`), its API's generation (`"API 4"`), or `null` where it named
 * neither, which a node before 3.0 does to a token without `fleet:read`.
 */
export class IncompatibleNodeError extends Error {
  readonly sdkVersion = VERSION;
  constructor(base: string, readonly nodeVersion: string | null) {
    const says = nodeVersion ? `says ${nodeVersion}` : "is older than 3.0 (it does not say which version it is)";
    super(
      `mycelium-ts ${VERSION} speaks to nodes of API ${API} (Mycelium ${API}.x), and the node at ${base} ${says}: ` +
        "nothing was sent. Upgrade the older of the two",
    );
    this.name = "IncompatibleNodeError";
  }
}

/** The nodes asked, by base URL. A refusal is not kept: an upgraded node is asked again. */
const looked = new Set<string>();
const switched = { off: false };

/** For this package's tests: forget what was asked, and with `off` ask nothing. Not exported from the package. */
export function resetLooks(off: boolean): void {
  looked.clear();
  switched.off = off;
}

/** The headers of every request: the bearer, and what sends it. No decision at a node rests on the second. */
export function requestHeaders(token: string | undefined): Record<string, string> {
  // A browser names itself, and a header it does not know of its own would cost a preflight.
  const inNode = Boolean((globalThis as { process?: { versions?: { node?: string } } }).process?.versions?.node);
  return { ...(inNode ? { "User-Agent": `mycelium-ts/${VERSION}` } : {}), ...authHeaders(token) };
}

/**
 * What `GET /health` says of the API: its generation, `0` for a Mycelium node that names none, `null` where the answer is not a
 * node's (a proxy's page, a route that is closed): unknown, and no mismatch.
 */
function apiOf(status: number, body: unknown): number | null {
  if (status !== 200 || typeof body !== "object" || body === null) return null;
  const { node_id, api } = body as { node_id?: unknown; api?: unknown };
  if (typeof node_id !== "string") return null;
  return typeof api === "number" ? api : 0;
}

/**
 * Ask the node at `base` which API it speaks, once; throws {@link IncompatibleNodeError} for another one than this SDK's. A node that
 * cannot be reached is asked again at the next call; any other silence (a timeout, a proxy's page) is taken once, and the call
 * gives its own error.
 */
export async function look(base: string, headers: Record<string, string>): Promise<void> {
  if (switched.off || looked.has(base)) return;
  const ask = async (path: string): Promise<{ status: number; body: unknown }> => {
    const r = await fetch(`${base}${path}`, { headers, signal: AbortSignal.timeout(LOOK_MS) });
    return { status: r.status, body: await r.json().catch(() => null) };
  };
  let api: number | null = null;
  let version: unknown;
  try {
    const health = await ask("/health");
    api = apiOf(health.status, health.body);
    if (api === 0) {
      const report = await ask("/gateway/guarantees");
      if (report.status === 200) version = (report.body as { version?: unknown } | null)?.version;
    }
  } catch (e) {
    if ((e as Error).name !== "TimeoutError") return;
    api = null;
  }
  if (api !== null && api !== API) {
    const named = typeof version === "string" && version !== "" ? version : null;
    if (api !== 0) throw new IncompatibleNodeError(base, `API ${api}`);
    if (named?.split(".")[0] !== String(API)) throw new IncompatibleNodeError(base, named);
  }
  looked.add(base);
}

/** `fetch` of `path` at the node at `base`, which is asked first which API it speaks. `/health` itself is never refused. */
export async function nodeFetch(base: string, path: string, init: RequestInit & { headers: Record<string, string> }): Promise<Response> {
  if (path !== "/health") await look(base, init.headers);
  return fetch(`${base}${path}`, init);
}
