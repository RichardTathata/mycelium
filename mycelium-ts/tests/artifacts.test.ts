/**
 * The artifact publish verb (plan A3). `fetch` is stubbed with the JSON
 * `/gateway/artifacts/publish` emits, so no node is needed. What is tested: the signed line goes
 * out untouched under the bearer, and a refusal keeps the gateway's own name for itself.
 */
import { MyceliumAgent } from "../src/agent";
import { ArtifactError } from "../src/artifacts";

const realFetch = globalThis.fetch;
afterAll(() => {
  globalThis.fetch = realFetch;
});

let seen: { url: string; method: string; body: unknown; auth: string | undefined }[] = [];

function stub(body: Record<string, unknown>, status = 200): void {
  seen = [];
  globalThis.fetch = (async (url: string | URL, init?: RequestInit) => {
    const headers = (init?.headers ?? {}) as Record<string, string>;
    seen.push({
      url: url.toString(),
      method: init?.method ?? "GET",
      body: init?.body ? JSON.parse(init.body as string) : null,
      auth: headers.Authorization,
    });
    return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  }) as unknown as typeof fetch;
}

const LINE = "01000102".repeat(20);
const arts = () => new MyceliumAgent("127.0.0.1", 1, 1000, { token: "artpub" }).artifacts();

test("publish posts the line as is under the bearer and returns the receipt", async () => {
  stub({ key: "installable/route/optimize/ab", artifact: "ab", signer: "ed25519:cd", kind: "wasm-component", provides: { ns: "route", name: "optimize" },
    operation_id: "127.0.0.1:1/00ab", application: "applied", local_durability: "not_configured", queued_for_gossip: false });
  const receipt = await arts().publish(`  ${LINE}\n`);
  expect(receipt.key).toBe("installable/route/optimize/ab");
  // ER12: the write's local rungs ride the receipt.
  expect([receipt.application, receipt.local_durability, receipt.queued_for_gossip]).toEqual(["applied", "not_configured", false]);
  expect(seen[0].url).toBe("http://127.0.0.1:1/gateway/artifacts/publish");
  expect(seen[0].method).toBe("POST");
  expect(seen[0].body).toEqual({ entry_hex: LINE });
  expect(seen[0].auth).toBe("Bearer artpub");
});

test("a refusal keeps the gateway's name for it", async () => {
  stub({ error: "untrusted publisher", detail: "ed25519:cd is not in this node's trusted publishers" }, 403);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "untrusted publisher", status: 403 });
  stub({ error: "insufficient scope", required_scope: "artifact:publish" }, 403);
  const err = await arts().publish(LINE).catch((e: unknown) => e);
  expect(err).toBeInstanceOf(ArtifactError);
  expect((err as ArtifactError).detail).toBe("artifact:publish");
  stub({ error: "librarian-managed signer", detail: "publish to the library instead" }, 409);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "librarian-managed signer", status: 409 });
  // ER12: the other 409, told apart by kind; and the 503 for a line refused before anything was applied.
  stub({ error: "superseded", detail: "a newer value already holds this key" }, 409);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "superseded", status: 409 });
  stub({ error: "not written", detail: "the KV write was refused before anything was applied: write rejected: key + value exceeds MAX_KV_WRITE_BYTES (10420224 bytes)" }, 503);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "not written", status: 503 });
  // ER43: a store at its live-entry cap is answered by name, `507 store_full` (mycelium-wasm-host/src/gateway.rs).
  stub({ error: "store_full", detail: "store_full: this node's store is at its live-entry cap (max_store_entries = 4) and refused installable/route/optimize/ab; nothing was applied, and the record was neither appended to the WAL nor gossiped" }, 507);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "store_full", status: 507 });
  // #1080: SR9's and SR5's 403s, kept snake_case as the gateway sends them (mycelium-wasm-host/src/gateway.rs).
  stub({ error: "reserved_namespace", detail: "artifact/x is a substrate namespace or a plumbing mark, which no publisher may provide (deprecations.md §235)" }, 403);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "reserved_namespace", status: 403, detail: "artifact/x is a substrate namespace or a plumbing mark, which no publisher may provide (deprecations.md §235)" });
  stub({ error: "namespace_not_bound", detail: "ed25519:cd has no binding on this node ([hosts].publisher_namespaces), so it may provide no namespace here, not route/x (deprecations.md §243)" }, 403);
  await expect(arts().publish(LINE)).rejects.toMatchObject({ kind: "namespace_not_bound", status: 403, detail: "ed25519:cd has no binding on this node ([hosts].publisher_namespaces), so it may provide no namespace here, not route/x (deprecations.md §243)" });
});
