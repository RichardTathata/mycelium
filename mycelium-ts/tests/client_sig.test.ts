/**
 * The client-signature vector (identity-and-lifecycle I1, D1′), shared with the gateway's Rust tests and the Python
 * SDK: the payload rebuilt from its inputs, and the signature the seed's key makes over it.
 */
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { ClientSigner, clientSignaturePayload, grantDecisionPayload, mcpBinding, shownFromRecord, signedBytes } from "../src/client_sig";
import { argumentsDigest } from "../src/a2a";

const V = JSON.parse(readFileSync(join(__dirname, "..", "..", "tests", "fixtures", "cs", "vector.json"), "utf8"));
const hex = (b: Uint8Array) => Buffer.from(b).toString("hex");

/** A consent principal's decision as a node reads it: `grant/decision-consent` over `payload`, for the vector's fleet. */
function verifyConsent(v: any, signed: any, payload: Uint8Array): boolean {
  const [point, carried] = [Buffer.from(v.graded.consent.point_hex, "hex"), Buffer.from(signed.sig, "base64")];
  const keyId = createHash("sha256").update("mycelium/key/v3\0\x02").update(point).digest();
  expect([carried.subarray(0, 9).toString("hex"), signed.f]).toEqual(["02" + keyId.subarray(0, 8).toString("hex"), v.fleet_id_hex]);
  return verify("sha256", signedBytes("grant/decision-consent", v.fleet_id_hex, point, payload), createPublicKey(v.graded.consent.spki_pem), carried.subarray(9));
}

test("a signer signs for one fleet, and says where its id is", () => {
  const key = Buffer.from(V.seed_hex, "hex");
  const file = { schema: "mycelium.client/1", principal: V.principal, fleet_id: V.fleet_id_hex };
  const signer = ClientSigner.fromClientFile(key, JSON.stringify(file), { instance: BigInt("0x" + V.instance_hex) });
  const digest = mcpBinding("weather.forecast", V.arguments)[2];
  const at = { issuedAtMs: V.issued_at_ms, counter: V.counter };
  expect(signer.sign("tools/call", V.resource, digest, at)).toEqual(V.meta);
  const elsewhere = new ClientSigner(key, V.principal, "ab".repeat(32), { instance: signer.instance }).sign("tools/call", V.resource, digest, at);
  expect(elsewhere.cs.f).toBe("ab".repeat(32));
  expect(elsewhere.cs.sig).not.toBe(V.meta.cs.sig);
  for (const none of [undefined, null, "", "fleet", V.fleet_id_hex.toUpperCase(), V.fleet_id_hex.slice(1), "0".repeat(64)]) {
    expect(() => new ClientSigner(key, V.principal, none as string)).toThrow(/mycelium tls issue --client/);
    expect(() => ClientSigner.fromClientFile(key, JSON.stringify({ ...file, fleet_id: none }))).toThrow(/mycelium tls issue --client/);
  }
  for (const wrong of [{ schema: "another" }, { principal: "" }, { principal: "consent:fleet/richard" }, { principal: "token:/forecaster" }, { principal: "token:fleet" }]) {
    expect(() => ClientSigner.fromClientFile(key, JSON.stringify({ ...file, ...wrong }))).toThrow(/mycelium tls issue --client/);
  }
});

test("the payload is the vector's", () => {
  const [op, res, digest] = mcpBinding("weather.forecast", V.arguments);
  expect([op, res, hex(digest)]).toEqual([V.operation, "tool:weather.forecast", V.arguments_digest_hex]);
  const msg = clientSignaturePayload(V.principal, op, V.resource, digest, BigInt(V.issued_at_ms), BigInt("0x" + V.instance_hex), BigInt(V.counter));
  expect(hex(msg)).toBe(V.payload_hex);
});

test("the signer produces the vector's cs and cn", () => {
  const signer = new ClientSigner(Buffer.from(V.seed_hex, "hex"), V.principal, V.fleet_id_hex, { instance: BigInt("0x" + V.instance_hex) });
  const [, , digest] = mcpBinding("weather.forecast", V.arguments);
  expect(signer.sign("tools/call", V.resource, digest, { issuedAtMs: V.issued_at_ms, counter: V.counter })).toEqual(V.meta);
});

test("each call takes the next counter and processes draw different instances", () => {
  const a = new ClientSigner(new Uint8Array(32).fill(1), "token:fleet/forecaster", V.fleet_id_hex);
  const b = new ClientSigner(new Uint8Array(32).fill(1), "token:fleet/forecaster", V.fleet_id_hex);
  const d = new Uint8Array(32);
  expect([0, 1, 2].map(() => a.sign("tools/call", "tool:x", d).cn.c)).toEqual([0, 1, 2]);
  expect(a.instance).not.toBe(b.instance);
});

test("the canonical arguments are the same in every language", () => {
  // #742's review, finding 1: RFC 8785, as the gateway and the Python SDK compute it.
  for (const c of V.canonical_cases) {
    expect(hex(argumentsDigest(c.arguments))).toBe(c.digest_hex);
  }
});

test("an integer beyond 2^53 is refused by the signer", () => {
  // #742's confirm round, finding 1: RFC 8785 cannot bind such an integer exactly; send large ids as strings.
  for (const text of V.unsafe_integer_cases) expect(() => mcpBinding("weather.forecast", JSON.parse(text))).toThrow(/2\^53/);
  for (const text of V.safe_integer_cases) expect(() => mcpBinding("weather.forecast", JSON.parse(text))).not.toThrow();
});

test("a name holding an @ is bound whole", () => {
  // #745's confirm round: the resource is signed whole, so a tool named `weather@v2` is not `weather`.
  const c = V.at_case;
  const [op, res, digest] = mcpBinding(c.name, c.arguments);
  expect([res, Buffer.from(digest).toString("hex")]).toEqual([c.resource, c.arguments_digest_hex]);
  const msg = clientSignaturePayload(V.principal, op, res, digest, BigInt(V.issued_at_ms), BigInt("0x" + V.instance_hex), BigInt(V.counter));
  expect(Buffer.from(msg).toString("hex")).toBe(c.payload_hex);
  const signer = new ClientSigner(Buffer.from(V.seed_hex, "hex"), V.principal, V.fleet_id_hex, { instance: BigInt("0x" + V.instance_hex) });
  expect(signer.sign(op, res, digest, { issuedAtMs: V.issued_at_ms, counter: V.counter }).cs.sig).toBe(c.signature);
});

test("RFC 8785 writes every sampled double as ECMAScript does, through the digest", () => {
  // #750's review, item 1: the shared fixture; here through the digest a signature and a mandate bind.
  const fx = JSON.parse(readFileSync(join(__dirname, "..", "..", "tests", "fixtures", "cs", "es_numbers.json"), "utf8"));
  const buf = Buffer.alloc(8);
  for (const [bits, want] of fx.cases as [string, string][]) {
    buf.write(bits, "hex");
    const x = buf.readDoubleBE(0);
    const expected = createHash("sha256").update(`{"x":${want}}`, "utf8").digest("hex");
    expect([bits, Buffer.from(argumentsDigest({ x })).toString("hex")]).toEqual([bits, expected]);
  }
});

test("the decision vector is the same in every language", () => {
  // Identity-and-lifecycle I3: the grant-decision signature, pinned for Rust, jest and pytest.
  const v = JSON.parse(readFileSync(join(__dirname, "..", "..", "tests", "fixtures", "decision", "vector.json"), "utf8"));
  const signer = new ClientSigner(Buffer.from(v.seed_hex, "hex"), v.decider, v.fleet_id_hex);
  for (const c of v.cases) {
    const msg = grantDecisionPayload(v.decider, v.node, v.agent, c.request, c.decision, c.ttl_secs ?? undefined, c.reason ?? undefined, BigInt(v.t));
    expect(Buffer.from(msg).toString("hex")).toBe(c.payload_hex);
    const signed = signer.signGrantDecision(v.node, v.agent, c.request, c.decision, { ttlSecs: c.ttl_secs ?? undefined, reason: c.reason ?? undefined, issuedAtMs: v.t });
    expect(signed).toEqual(c.signed);
  }
});

test("the graded decision vector is the same in every language", () => {
  // Identity-and-lifecycle I7: the grade inside the signed payload. A service naming `service` (Ed25519, reproduced
  // exactly), and a consent principal's P-256 decisions (ECDSA is randomised, so each pinned signature is verified).
  const v = JSON.parse(readFileSync(join(__dirname, "..", "..", "tests", "fixtures", "decision", "vector.json"), "utf8"));
  const signer = new ClientSigner(Buffer.from(v.seed_hex, "hex"), v.decider, v.fleet_id_hex);
  for (const c of v.graded.service) {
    const msg = grantDecisionPayload(v.decider, v.node, v.agent, c.request, c.decision, c.ttl_secs ?? undefined, c.reason ?? undefined, BigInt(v.t), c.grade);
    expect(Buffer.from(msg).toString("hex")).toBe(c.payload_hex);
    const signed = signer.signGrantDecision(v.node, v.agent, c.request, c.decision, { ttlSecs: c.ttl_secs ?? undefined, reason: c.reason ?? undefined, issuedAtMs: v.t, grade: c.grade });
    expect(signed).toEqual(c.signed);
  }
  const consent = v.graded.consent;
  expect(consent.cases.map((c: { grade: string }) => c.grade).sort()).toEqual(["os_presence(macos, unbound)", "recording", "tty"]);
  for (const c of consent.cases) {
    expect(c.signed.grade).toBe(c.grade);
    expect(Buffer.from(c.signed.k, "base64").toString("hex")).toBe(consent.point_hex);
    const msg = grantDecisionPayload(consent.decider, v.node, v.agent, c.request, c.decision, c.ttl_secs ?? undefined, c.reason ?? undefined, BigInt(v.t), c.grade);
    expect(Buffer.from(msg).toString("hex")).toBe(c.payload_hex);
    expect(verifyConsent(v, c.signed, msg)).toBe(true);
    // A relay altering the grade: the signature is over the grade it was signed with.
    for (const other of ["tty", "os_presence(macos, unbound)", "recording", "service", undefined]) {
      if (other === c.grade) continue;
      const altered = grantDecisionPayload(consent.decider, v.node, v.agent, c.request, c.decision, c.ttl_secs ?? undefined, c.reason ?? undefined, BigInt(v.t), other);
      expect(verifyConsent(v, c.signed, altered)).toBe(false);
    }
  }
});

test("the shown decision vector is the same in every language", () => {
  // Identity-and-lifecycle I7-S: what the decider saw, after the grade. A service naming the block (Ed25519,
  // reproduced exactly) and a consent principal's P-256 decisions (verified, and refused with any one field altered
  // or the block removed).
  const v = JSON.parse(readFileSync(join(__dirname, "..", "..", "tests", "fixtures", "decision", "vector.json"), "utf8"));
  const signer = new ClientSigner(Buffer.from(v.seed_hex, "hex"), v.decider, v.fleet_id_hex);
  expect(v.shown.service.length).toBeGreaterThanOrEqual(3);
  for (const c of v.shown.service) {
    const sh = c.shown;
    const msg = grantDecisionPayload(v.decider, v.node, v.agent, c.request, c.decision, c.ttl_secs ?? undefined, c.reason ?? undefined, BigInt(v.t), c.grade, sh);
    expect(Buffer.from(msg).toString("hex")).toBe(c.payload_hex);
    const record = { tool: sh.tool, resource: sh.resource, arguments_digest: sh.arguments_digest, expires_at_ms: sh.request_expires_at_ms };
    expect(shownFromRecord(record)).toEqual(sh);
    const signed = signer.signGrantDecision(v.node, v.agent, c.request, c.decision, { ttlSecs: c.ttl_secs ?? undefined, reason: c.reason ?? undefined, issuedAtMs: v.t, shown: shownFromRecord(record) });
    expect(signed).toEqual(c.signed);
  }
  for (const c of v.shown.consent.cases) {
    const sh = c.shown;
    const args = [v.shown.consent.decider, v.node, v.agent, c.request, c.decision, c.ttl_secs ?? undefined, c.reason ?? undefined, BigInt(v.t), c.grade] as const;
    const msg = grantDecisionPayload(...args, sh);
    expect([Buffer.from(msg).toString("hex"), c.signed.shown]).toEqual([c.payload_hex, sh]);
    expect(verifyConsent(v, c.signed, msg)).toBe(true);
    for (const [field, value] of [["tool", sh.tool + "x"], ["resource", sh.resource + "x"], ["arguments_digest", sh.arguments_digest.toUpperCase()], ["request_expires_at_ms", sh.request_expires_at_ms + 1]]) {
      expect(verifyConsent(v, c.signed, grantDecisionPayload(...args, { ...sh, [field as string]: value }))).toBe(false);
    }
    expect(verifyConsent(v, c.signed, grantDecisionPayload(...args))).toBe(false);
  }
});

test("a signer naming the block names service, and never on a revocation", () => {
  const signer = new ClientSigner(Buffer.alloc(32, 7), "token:fleet/treasurer", V.fleet_id_hex);
  const sh = { tool: "t", resource: "tool:t@n", arguments_digest: "ab", request_expires_at_ms: 9 };
  expect(signer.signGrantDecision("n", "a", "r", "issue", { issuedAtMs: 1, shown: sh }).grade).toBe("service");
  expect(() => signer.signGrantDecision("n", "a", "r", "revoke", { issuedAtMs: 1, shown: sh })).toThrow();
  expect(() => signer.signGrantDecision("n", "a", "r", "issue", { issuedAtMs: 1, shown: { ...sh, request_expires_at_ms: "9" as unknown as number } })).toThrow();
});

test("a service signer names the grade service or none", () => {
  // I7: a ClientSigner's key is a client certificate's Ed25519 key; a consent grade is a consent key's.
  const signer = new ClientSigner(Buffer.alloc(32, 7), "token:fleet/treasurer", V.fleet_id_hex);
  expect("grade" in signer.signGrantDecision("n", "a", "r", "issue", { ttlSecs: 60, issuedAtMs: 1 })).toBe(false);
  expect(signer.signGrantDecision("n", "a", "r", "issue", { ttlSecs: 60, issuedAtMs: 1, grade: "service" }).grade).toBe("service");
  for (const grade of ["tty", "os_presence(macos, unbound)", "recording", ""]) {
    expect(() => signer.signGrantDecision("n", "a", "r", "issue", { ttlSecs: 60, issuedAtMs: 1, grade: grade as "service" })).toThrow();
  }
});
