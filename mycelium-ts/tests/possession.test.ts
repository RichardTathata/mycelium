/**
 * A grant held by a client, and the SDK's `tools/call` and A2A clients signing as it (identity-and-lifecycle I1).
 * The possession vector — `tests/fixtures/possession/vector.json` — is shared with the gateway's Rust tests (which
 * check it with the gateway's own functions and verifier) and the Python SDK. The clients run against a replaced
 * fetch that records what they sent; the signatures in it are verified here, as the provider would.
 */
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { A2aClient, argumentsDigest, mandateArgumentsDigest, mandateRequestBytes, taskParams } from "../src/a2a";
import { ClientSigner, a2aBinding, clientSignaturePayload, mandateCanonicalBytes, mandateDigest, mcpBinding, possessionPayload, signedBytes, type SignedMandateGrant } from "../src/client_sig";
import { GrantNotIssuedError, McpClient } from "../src/mcp";

const V = JSON.parse(readFileSync(join(__dirname, "..", "..", "tests", "fixtures", "possession", "vector.json"), "utf8"));
const GRANT = V.grant as SignedMandateGrant;
const HOLDER = Buffer.from(V.holder_seed_hex, "hex");
const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");

/** The signature `sigB64` as a record carries it, checked as a node of the vector's fleet checks it. */
function verifies(domain: string, keyB64: string, payload: Uint8Array, sigB64: string): boolean {
  const [raw, carried] = [Buffer.from(keyB64, "base64"), Buffer.from(sigB64, "base64")];
  const keyId = createHash("sha256").update("mycelium/key/v3\0\x01").update(raw).digest();
  expect(hex(carried.subarray(0, 9))).toBe("01" + hex(keyId.subarray(0, 8)));
  const key = createPublicKey({ key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), raw]), format: "der", type: "spki" });
  return verify(null, signedBytes(domain, V.fleet_id_hex, raw, payload), key, carried.subarray(9));
}

type Call = { url: string; method: string; body: any };
const calls: Call[] = [];
let answer: unknown = {};
let delayMs = 0;
const realFetch = globalThis.fetch;
beforeAll(() => {
  globalThis.fetch = (async (input: Parameters<typeof fetch>[0], init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString();
    const body = init?.body ? JSON.parse(String(init.body)) : undefined;
    calls.push({ url, method: init?.method ?? "GET", body });
    if (delayMs) {
      await new Promise<void>((resolve, reject) => {
        const t = setTimeout(resolve, delayMs);
        init?.signal?.addEventListener("abort", () => { clearTimeout(t); reject(init.signal!.reason); });
      });
    }
    let out: unknown = answer;
    if (url.endsWith("/mcp")) out = { jsonrpc: "2.0", id: body.id, result: { content: [{ type: "text", text: "sunny" }] } };
    else if (url.endsWith("/a2a")) out = { jsonrpc: "2.0", id: 1, result: { id: "t", status: { state: "completed" }, artifacts: [{ parts: [{ type: "text", text: "done" }] }] } };
    else if (url.endsWith("/gateway/grants/request")) out = { ok: true, request: "r-1", key: "grant/ab/r-1", resource: V.resource, reused: false };
    return new Response(JSON.stringify(out), { status: 200, headers: { "content-type": "application/json" } });
  }) as typeof fetch;
});
afterAll(() => { globalThis.fetch = realFetch; });
beforeEach(() => { calls.length = 0; delayMs = 0; delete process.env.MYCELIUM_GATEWAY_TOKEN; });

const csPayload = (s: ClientSigner, meta: any, [op, res, digest]: [string, string, Uint8Array]) =>
  clientSignaturePayload(s.principal, op, res, digest, BigInt(meta.cn.t), BigInt("0x" + meta.cn.i), BigInt(meta.cn.c));

test("the possession vector is rebuilt from its inputs", () => {
  expect(hex(mandateCanonicalBytes(GRANT.mandate))).toBe(V.mandate_canonical_hex);
  expect(hex(mandateDigest(GRANT.mandate))).toBe(V.mandate_digest_hex);
  expect(hex(mandateArgumentsDigest(V.arguments))).toBe(V.arguments_digest_hex);
  const request = mandateRequestBytes(V.operation, V.resource, mandateArgumentsDigest(V.arguments));
  expect(hex(request)).toBe(V.request_hex);
  expect(hex(possessionPayload(GRANT.mandate, request))).toBe(V.possession_payload_hex);
  // The issuer signs the mandate's bytes as `mandate/grant` for one fleet (docs/reference/signatures.md).
  expect(verifies("mandate/grant", V.issuer_key_b64, mandateCanonicalBytes(GRANT.mandate), GRANT.signature)).toBe(true);
});

test("the mandate digest is RFC 8785, an unsafe integer is refused, and a float grant is admitted", () => {
  // Identity-and-lifecycle I3 (section 9 O1): floats in exponent form and a key outside the BMP, as the gateway's own
  // arguments_digest computes them in Rust; the mandate digest is the signature's now.
  for (const c of V.digest_cases) {
    expect([c.canonical, hex(mandateArgumentsDigest(c.arguments))]).toEqual([c.canonical, c.digest_hex]);
    expect(hex(argumentsDigest(c.arguments))).toBe(c.digest_hex);
  }
  for (const raw of V.unsafe_cases) expect(() => mandateArgumentsDigest(JSON.parse(raw))).toThrow(/2\^53/);
  // What JSON.stringify leaves out of the body is left out of the digest.
  expect(hex(mandateArgumentsDigest({ a: undefined, b: 1, f: () => 1 }))).toBe(hex(mandateArgumentsDigest({ b: 1 })));
  expect(hex(mandateArgumentsDigest({ l: [undefined, 1] }))).toBe(hex(mandateArgumentsDigest({ l: [null, 1] })));
  // The proof for a grant bound to floats is the one the vector pins.
  const f = V.float_grant;
  expect(hex(mandateArgumentsDigest(f.arguments))).toBe(f.arguments_digest_hex);
  expect(new ClientSigner(HOLDER, V.principal, V.fleet_id_hex).provePossession(f.grant, V.operation, V.resource, f.arguments).possession).toBe(f.possession);
});

test("the signer proves possession as the vector does, and only for its own grant", () => {
  const signer = new ClientSigner(HOLDER, V.principal, V.fleet_id_hex);
  expect(signer.provePossession(GRANT, V.operation, V.resource, V.arguments)).toEqual({ grant: GRANT, possession: V.possession });
  expect(() => new ClientSigner(HOLDER, "token:fleet/someone-else", V.fleet_id_hex).provePossession(GRANT, "tools/call", "tool:weather.forecast", {})).toThrow(/held by/);
});

test("a tools/call is signed and presents its grant with a proof for this call", async () => {
  const signer = new ClientSigner(HOLDER, V.principal, V.fleet_id_hex);
  const mcp = new McpClient("http://127.0.0.1:8300", { token: "fc", signer });
  const result = (await mcp.callTool("weather.forecast", V.arguments, { grant: GRANT, correlation: "run-1" })) as any;
  expect(result.content[0].text).toBe("sunny");
  const { url, body } = calls[calls.length - 1];
  expect([url.split("8300")[1], body.method, body.params.name]).toEqual(["/mcp", "tools/call", "weather.forecast"]);
  const meta = body.params._meta;
  expect(verifies("call/client", meta.cs.k, csPayload(signer, meta, mcpBinding("weather.forecast", body.params.arguments)), meta.cs.sig)).toBe(true);
  expect(meta.mandate.grant).toEqual(GRANT);
  const request = mandateRequestBytes("tools/call", "tool:weather.forecast", mandateArgumentsDigest(body.params.arguments));
  expect(verifies("mandate/possession", V.holder_key_b64, possessionPayload(GRANT.mandate, request), meta.mandate.possession)).toBe(true);
  expect(meta.correlation).toBe("run-1");
});

test("an unsigned client sends no _meta, and an unsafe integer or a grant without a signer is refused before sending", async () => {
  await new McpClient("http://127.0.0.1:8300").callTool("weather.forecast", { city: "Lyon" });
  expect(calls[calls.length - 1].body.params._meta).toBeUndefined();
  const sent = calls.length;
  await expect(new McpClient("http://127.0.0.1:8300", { signer: new ClientSigner(HOLDER, V.principal, V.fleet_id_hex) }).callTool("weather.forecast", { id: 2 ** 60 })).rejects.toThrow(/2\^53/);
  await expect(new McpClient("http://127.0.0.1:8300").callTool("weather.forecast", {}, { grant: GRANT })).rejects.toThrow(/signer/);
  expect(calls.length).toBe(sent);
});

test("the grant verbs ask and read the caller's own answer", async () => {
  const mcp = new McpClient("http://127.0.0.1:8300", { token: "fc" });
  const asked = await mcp.requestGrant("weather.forecast", { city: "Lyon" }, { argumentsClass: "public", windowSecs: 30 });
  expect(asked.request).toBe("r-1");
  expect(calls[calls.length - 1].body).toEqual({ tool: "weather.forecast", arguments: { city: "Lyon" }, arguments_class: "public", window_secs: 30 });
  answer = { ok: true, state: "issued", grant: GRANT };
  expect((await mcp.waitForGrant("01a1-10.0.0.2:7946")).grant).toEqual(GRANT);
  expect(calls[calls.length - 1].url).toMatch(/\/gateway\/grants\/request\/01a1-10\.0\.0\.2%3A7946$/);
  answer = { ok: true, state: "refused", refusal: { reason: "not today" } };
  await expect(mcp.waitForGrant("r-1")).rejects.toBeInstanceOf(GrantNotIssuedError);
});

test("an A2A send and stream are signed over the skill and the text", async () => {
  const signer = new ClientSigner(HOLDER, V.principal, V.fleet_id_hex);
  expect(await new A2aClient("http://127.0.0.1:8300", { signer }).send("depot/dispatch", "go")).toBe("done");
  const meta = calls[calls.length - 1].body.params._meta;
  expect(verifies("call/client", meta.cs.k, csPayload(signer, meta, a2aBinding("depot/dispatch", "go")), meta.cs.sig)).toBe(true);
  const streamed = (taskParams("t", "depot/dispatch", "go", undefined, signer)._meta as any);
  expect(streamed.cn.c).toBe(meta.cn.c + 1);
  expect(verifies("call/client", streamed.cs.k, csPayload(signer, streamed, a2aBinding("depot/dispatch", "go")), streamed.cs.sig)).toBe(true);
  expect(taskParams("t", "depot/dispatch", "go")._meta).toBeUndefined();
});

test("a wait ends within its timeout even when a read is slow", async () => {
  // #744's review, item 5: each read is bounded by the time left.
  answer = { ok: true, state: "pending" };
  delayMs = 1_500;
  const started = Date.now();
  const mcp = new McpClient("http://127.0.0.1:8300", { timeoutMs: 10_000 });
  await expect(mcp.waitForGrant("r-1", { timeoutMs: 400, pollMs: 100 })).rejects.toMatchObject({ state: "pending" });
  expect(Date.now() - started).toBeLessThan(1_000);
});

test("a signed call's digest is of the body the gateway receives: undefined, functions and toJSON as JSON.stringify sends them", async () => {
  // #744's review, round 2: `cs` is JCS over the arguments; a member JSON.stringify drops is not in the body, so it is
  // not in the digest — at the top level, nested, and as `null` inside an array — and `toJSON` is what is sent.
  const cases: Record<string, unknown>[] = [
    { city: "Lyon", gone: undefined },
    { outer: { x: undefined, y: 2, f: () => 1 } },
    { list: [undefined, 1, () => 1, { z: undefined }] },
    { when: new Date(0) },
  ];
  for (const args of cases) {
    const body = JSON.parse(JSON.stringify(args));
    expect(hex(argumentsDigest(args))).toBe(hex(argumentsDigest(body)));
    expect(hex(mandateArgumentsDigest(args))).toBe(hex(mandateArgumentsDigest(body)));
  }
  // Through the client: the signature verifies over the arguments as the body carries them.
  const signer = new ClientSigner(HOLDER, V.principal, V.fleet_id_hex);
  const mcp = new McpClient("http://127.0.0.1:8300", { signer });
  for (const args of cases) {
    await mcp.callTool("weather.forecast", args);
    const { body } = calls[calls.length - 1];
    const meta = body.params._meta;
    expect(verifies("call/client", meta.cs.k, csPayload(signer, meta, mcpBinding("weather.forecast", body.params.arguments)), meta.cs.sig)).toBe(true);
  }
});
