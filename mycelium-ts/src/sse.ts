import { createParser, type ParseEvent } from "eventsource-parser";
import { reach } from "./version";

/** Options for {@link sseStream}. */
export interface SseOptions {
  /**
   * The most parsed events held for a consumer that has not taken them yet (default 1024). Past
   * it the stream throws `SseOverflowError` — an ordered stream is never silently dropped from.
   */
  maxPending?: number;
  /**
   * Cancels the request and ends the stream when aborted: the generator returns, with no error. Read before the
   * request is made and before each event is handed out, so a signal aborted before the stream starts makes no
   * request, and no event parsed before an abort is yielded after it (ER27; before it, an already-aborted signal was
   * never seen and the buffered events of one chunk were all yielded).
   */
  signal?: AbortSignal;
  /**
   * Maps a refused request (a non-2xx answer, its body parsed as JSON when it is JSON) to the error to throw,
   * or `undefined` for the generic one. Lets a caller raise its typed refusal instead of an SSE failure.
   */
  refusal?: (status: number, body: unknown) => Error | undefined;
  /** Called once the request is answered `2xx` with a body, before any event is read: the stream is open. */
  onOpen?: () => void;
}

/** A consumer fell further behind than `maxPending`; the stream was closed rather than truncated. */
export class SseOverflowError extends Error {
  constructor(public readonly maxPending: number) {
    super(`SSE consumer fell behind: more than ${maxPending} events pending (maxPending); the stream was closed rather than dropping an event`);
    this.name = "SseOverflowError";
  }
}

/**
 * Reads an SSE stream from `url` (a GET request, or `method` with `body`: `mcp/provide` is a POST) and yields parsed
 * objects. `parse` receives the
 * event's `data` and its `event` name (the gateway sends a signal's kind as the event name).
 *
 * **The stream has a lifetime** (realignment repairs S3; the review's F09). It reads on demand — no
 * background pump — so a slow consumer applies backpressure to the connection instead of growing a
 * buffer; and when the generator ends for any reason (`break`, `return()`, a thrown error, or
 * `options.signal`) the reader is cancelled and the request aborted, closing the connection. Before
 * this, a consumer that stopped left the read loop and the connection running, buffering every later
 * event without bound.
 */
export async function* sseStream<T>(
  /** With `base`, the node there is asked first which API it speaks. */
  target: string | { url: string; base?: string; headers?: Record<string, string>; method?: string; body?: string },
  // `event` is the SSE event name (a string, or undefined). Typed loosely so an existing caller that
  // passes `JSON.parse` — whose second parameter is a reviver — keeps compiling; at run time
  // `JSON.parse` ignores a second argument that is not a function.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  parse: (data: string, event?: any) => T,
  options: SseOptions = {},
): AsyncGenerator<T> {
  const { url, base, headers, method, body } =
    typeof target === "string" ? { url: target, base: undefined, headers: undefined, method: undefined, body: undefined } : target;
  const maxPending = Math.max(1, options.maxPending ?? 1024);
  // An aborted signal's `abort` event has fired already and does not fire again: read it, and ask for nothing.
  if (options.signal?.aborted) return;
  const controller = new AbortController();
  const onAbort = () => controller.abort();
  options.signal?.addEventListener("abort", onAbort, { once: true });

  let resp: Response;
  try {
    const request = () => fetch(url, { method, body, headers, signal: controller.signal });
    resp = await (base === undefined ? request() : reach(base, headers ?? {}, request));
  } catch (e) {
    options.signal?.removeEventListener("abort", onAbort);
    if (options.signal?.aborted) return;
    throw e;
  }
  if (!resp.ok || !resp.body) {
    // The abort listener stays until the refusal's body is read: a stalled body is cut by the caller's abort,
    // which ends the stream (review round 1 of ER27; before it the listener went first and the read hung).
    try {
      if (!resp.ok && options.refusal) {
        let text: string | undefined;
        try {
          text = await resp.text();
        } catch (e) {
          if (options.signal?.aborted) return;
          throw e;
        }
        let body: unknown = undefined;
        try {
          body = JSON.parse(text);
        } catch {
          // not JSON: the generic error below
        }
        const typed = options.refusal(resp.status, body);
        if (typed) throw typed;
      }
    } finally {
      options.signal?.removeEventListener("abort", onAbort);
    }
    throw new Error(`SSE request failed: ${resp.status} ${resp.statusText}`);
  }
  // A page in place of the stream, a proxy's login say, would be read to its end as a stream with no event.
  const content = resp.headers.get("content-type") ?? "";
  if (content.split(";")[0].trim().toLowerCase() !== "text/event-stream") {
    options.signal?.removeEventListener("abort", onAbort);
    controller.abort();
    throw new Error(`not an event stream: HTTP ${resp.status}, content type "${content}" (a proxy's page?)`);
  }
  options.onOpen?.();
  const reader = resp.body.getReader();
  const decoder = new TextDecoder();
  const pending: T[] = [];
  const parser = createParser((event: ParseEvent) => {
    if (event.type !== "event") return;
    if (event.data === "[DONE]") return;
    try {
      pending.push(parse(event.data, event.event));
    } catch {
      // skip a malformed frame
    }
  });

  try {
    while (true) {
      while (pending.length > 0) {
        if (options.signal?.aborted) return;
        yield pending.shift()!;
      }
      if (options.signal?.aborted) return;
      let chunk: Awaited<ReturnType<typeof reader.read>>;
      try {
        chunk = await reader.read();
      } catch (e) {
        // The caller's abort cancels the read; that is the stream ending, not failing.
        if (options.signal?.aborted) return;
        throw e;
      }
      if (chunk.done) return;
      parser.feed(decoder.decode(chunk.value, { stream: true }));
      if (pending.length > maxPending) {
        throw new SseOverflowError(maxPending);
      }
    }
  } finally {
    options.signal?.removeEventListener("abort", onAbort);
    controller.abort();
    await reader.cancel().catch(() => {});
  }
}
