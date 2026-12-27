/**
 * The signing envelope's golden vectors (`tests/fixtures/sig-v3/`, `docs/reference/signatures.md`): the signed bytes
 * rebuilt in TypeScript from their fields, OpenSSL's signatures checked, and every changed vector refused by the name it
 * states. The Rust and Python tests read the same files. The SDK has no public function for this form yet; the builder
 * and the verifier below are the test's own.
 *
 * A library's ordinary Ed25519 `verify` accepts signatures Mycelium refuses, so `ed25519Holds` makes the other checks of
 * the reference itself. One it does not make: a key with a part of small order (`mixed_order`) needs curve arithmetic,
 * and only the Rust test refuses those.
 *
 * Node checks ML-DSA from version 24 on. On an older one the ML-DSA half of a pair is not checked here: its Ed25519 half
 * is, over bytes that name both, and the cases that only the ML-DSA half tells apart are left to the other two suites.
 */
import { createHash, createPrivateKey, createPublicKey, sign, verify, KeyObject } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { holdsUnsafeInteger } from "../src/client_sig";

const DIR = join(__dirname, "..", "..", "tests", "fixtures", "sig-v3");
const FILES: any[] = readdirSync(DIR).filter((n) => n.endsWith(".json")).sort().map((n) => JSON.parse(readFileSync(join(DIR, n), "utf8")));
const [ED25519, P256, PAIR] = [1, 2, 3];
const SPKI = {
  ed25519: Buffer.from("302a300506032b6570032100", "hex"),
  p256: Buffer.from("3059301306072a8648ce3d020106082a8648ce3d030107034200", "hex"),
  mlDsa65: Buffer.from("308207b2300b0609608648016503040312038207a100", "hex"),
};
const PKCS8_ED25519 = Buffer.from("302e020100300506032b657004220420", "hex");

const unhex = (s: string) => Buffer.from(s, "hex");
const publicKey = (prefix: Buffer, raw: Buffer): KeyObject => createPublicKey({ key: Buffer.concat([prefix, raw]), format: "der", type: "spki" });

const [P, L] = [2n ** 255n - 19n, 2n ** 252n + 27742317777372353535851937790883648493n];
const P256_N = 0xffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551n;
const KEYS = JSON.parse(readFileSync(join(DIR, "refused-keys", "ed25519.json"), "utf8"));
const SMALL_ORDER = new Set<string>(KEYS.refused.filter((k: any) => k.expect === "small_order").map((k: any) => k.key_hex));
const littleEndian = (b: Buffer): bigint => BigInt("0x" + Buffer.from(b).reverse().toString("hex"));

function ed25519KeyRefusal(key: Buffer): string | null {
  const n = littleEndian(key);
  const y = n & ((1n << 255n) - 1n);
  if (y >= P || (n >> 255n === 1n && (y === 1n || y === P - 1n))) return "encoding";
  return SMALL_ORDER.has(key.toString("hex")) ? "small_order" : null;
}

/** The library's check, and those it leaves out: a sound key, `S` below the order, an `R` not of small order. */
function ed25519Holds(key: Buffer, sig: Buffer, message: Buffer): boolean {
  if (ed25519KeyRefusal(key) || SMALL_ORDER.has(sig.subarray(0, 32).toString("hex")) || littleEndian(sig.subarray(32)) >= L) return false;
  return verify(null, message, publicKey(SPKI.ed25519, key), sig);
}

/** `s` of a DER signature whose integers are where the vectors have them, or `null`. */
function p256S(sig: Buffer): bigint | null {
  const at = 4 + sig[3];
  return sig[0] === 0x30 && sig[1] === sig.length - 2 && sig[at] === 2 && at + 2 + sig[at + 1] === sig.length ? BigInt("0x" + sig.subarray(at + 2).toString("hex")) : null;
}

const checksMlDsa = (() => {
  try {
    publicKey(SPKI.mlDsa65, Buffer.alloc(1952));
    return true;
  } catch {
    return false;
  }
})();

const keyId = (suite: number, raw: Buffer): Buffer =>
  createHash("sha256").update("mycelium/key/v3\0").update(Buffer.from([suite])).update(raw).digest();

function signedBytes(suite: number, domain: string, scopeKind: number, scopeId: Buffer, key: Buffer, payload: Buffer): Buffer {
  const name = Buffer.from(domain, "ascii");
  const n = Buffer.alloc(8);
  n.writeBigUInt64LE(BigInt(payload.length));
  return Buffer.concat([Buffer.from("mycelium/sig/v3\0"), Buffer.from([suite, name.length]), name, Buffer.from([scopeKind]), scopeId, key, n, payload]);
}

/** Why `carried` is refused, by the names the Rust verifier uses, or `null` when it verifies. */
function refusal(file: any, carried: Buffer, payload: Buffer, domain: string, scopeId: Buffer): string | null {
  const suite: number = file.suite;
  const raw = Buffer.from(file.public_key, "base64");
  if (![ED25519, P256, PAIR].includes(carried[0])) return "suite_unknown";
  if (carried.length <= 9) return "signature_length";
  if (carried[0] !== suite) return "suite_unexpected";
  const sig = carried.subarray(9);
  if (suite === PAIR && [64, 3309].includes(sig.length)) return "pair_half_missing";
  if (suite === PAIR && [128, 6618].includes(sig.length)) return "pair_half_repeated";
  const fits = suite === ED25519 ? sig.length === 64 : suite === P256 ? sig.length >= 8 && sig.length <= 72 : sig.length === 64 + 3309;
  if (!fits) return "signature_length";
  const key = keyId(suite, raw);
  if (!carried.subarray(1, 9).equals(key.subarray(0, 8))) return "key_hint";
  const message = signedBytes(suite, domain, file.scope_kind, scopeId, key, payload);
  if (suite === P256) {
    const s = p256S(sig);
    if (s === null) return "signature";
    if (s > P256_N / 2n) return "p256_high_s";
  }
  if (suite === P256) return verify("sha256", message, publicKey(SPKI.p256, raw), sig) ? null : "signature";
  const ed = raw.subarray(0, 32);
  if (suite === ED25519) return ed25519Holds(ed, sig, message) ? null : "signature";
  const first = ed25519Holds(ed, sig.subarray(0, 64), message);
  const second = checksMlDsa ? verify(null, message, publicKey(SPKI.mlDsa65, raw.subarray(32)), sig.subarray(64)) : first;
  if (first && second) return null;
  if (first !== second) return first ? "pair_ml_dsa_half" : "pair_ed25519_half";
  return ed25519Holds(ed, sig.subarray(3309), message) ? "pair_halves_swapped" : "signature";
}

test("there are vectors of every suite", () => {
  expect(new Set(FILES.map((f) => f.suite))).toEqual(new Set([ED25519, P256, PAIR]));
  expect(FILES.length).toBeGreaterThan(30);
});

test("the bytes and the signatures are the vectors'", () => {
  for (const file of FILES) {
    const key = keyId(file.suite, Buffer.from(file.public_key, "base64"));
    expect(key.toString("hex")).toBe(file.key_id_hex);
    for (const v of file.vectors) {
      const [payload, carried, scopeId] = [unhex(v.payload_hex), Buffer.from(v.signature, "base64"), unhex(file.scope_id_hex)];
      const message = signedBytes(file.suite, file.domain, file.scope_kind, scopeId, key, payload);
      expect(message.toString("hex")).toBe(v.signed_bytes_hex);
      expect([file.domain, refusal(file, carried, payload, file.domain, scopeId)]).toEqual([file.domain, null]);
      if (file.secret_hex.ed25519) {
        // Deterministic, alone and as half of a pair.
        const seed = createPrivateKey({ key: Buffer.concat([PKCS8_ED25519, unhex(file.secret_hex.ed25519)]), format: "der", type: "pkcs8" });
        expect(sign(null, message, seed).equals(carried.subarray(9, 73))).toBe(true);
      }
    }
  }
});

test("every changed vector is refused by the name it states", () => {
  const onlyMlDsaTells = new Set(["pair_ml_dsa_half", "pair_ed25519_half"]);
  let checked = 0;
  for (const file of FILES) {
    const carried: Buffer[] = file.vectors.map((v: any) => Buffer.from(v.signature, "base64"));
    for (const c of file.cases) {
      if (!checksMlDsa && onlyMlDsaTells.has(c.expect)) continue;
      const pieces = c.carried ?? [{ at: 0, len: carried[0].length }];
      const changed = Buffer.concat(pieces.map((p: any) => (p.hex !== undefined ? unhex(p.hex) : carried[p.of ?? 0].subarray(p.at, p.at + p.len))));
      const got = refusal(file, changed, unhex(c.payload_hex ?? file.vectors[0].payload_hex), c.domain ?? file.domain, unhex(c.scope_id_hex ?? file.scope_id_hex));
      expect([file.domain, c.name, got]).toEqual([file.domain, c.name, c.expect]);
      checked++;
    }
  }
  expect(checked).toBeGreaterThan(200);
});

test("a key that is not sound is refused by name", () => {
  expect(ed25519KeyRefusal(unhex(KEYS.accepted_hex))).toBeNull();
  const checked = KEYS.refused.filter((k: any) => k.expect !== "mixed_order");
  expect([SMALL_ORDER.size, checked.length]).toEqual([8, 13]);
  for (const c of checked) expect([c.name, ed25519KeyRefusal(unhex(c.key_hex))]).toEqual([c.name, c.expect]);
});

// AgentFacts, read as docs/reference/signatures.md tells a reader outside the fleet to.
const FACTS = JSON.parse(readFileSync(join(DIR, "..", "agentfacts", "vector.json"), "utf8"));

/** RFC 8785: members in the order of their UTF-16 code units, scalars as ECMAScript writes them. */
function canonicalJson(value: any): string {
  if (Array.isArray(value)) return `[${value.map(canonicalJson).join(",")}]`;
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  return `{${Object.keys(value).sort().map((k) => `${JSON.stringify(k)}:${canonicalJson(value[k])}`).join(",")}}`;
}

/** Why an AgentFacts document, or with `atNode` the field that stood at that node's place, is refused. */
function factsRefusal(body: any, publicKeyB64: string, atNode?: string): string | null {
  if (body.fleet === undefined) return "not_this_form";
  let [domain, payload, carried] = ["facts/document", body.document, body.signature_b64];
  if (atNode === undefined) {
    if (body.domain !== "facts/document") return "another_kind";
  } else {
    if (body.node !== atNode) return "another_node";
    [domain, payload, carried] = ["facts/field", { f: body.field, n: body.node, t: body.issued_at_ms, v: body.value }, body.signature];
  }
  if (holdsUnsafeInteger(payload)) return "unsafe_number";
  const file = { suite: ED25519, scope_kind: 2, public_key: publicKeyB64 };
  const why = refusal(file, Buffer.from(carried, "base64"), Buffer.from(canonicalJson(payload), "utf8"), domain, unhex(body.fleet));
  const named = atNode === undefined ? body.document.certification?.publicKey : undefined;
  return why === null && named !== undefined && named !== publicKeyB64 ? "another_key_named" : why;
}

test("an AgentFacts document and a board are checked from what they state", () => {
  const document = JSON.parse(FACTS.document_served);
  expect(canonicalJson(document.document)).toBe(FACTS.document_payload);
  expect(factsRefusal(document, document.public_key_b64)).toBeNull();
  const board = JSON.parse(FACTS.board_served);
  expect(board.domain).toBe("facts/field");
  const [node] = board.nodes;
  const [field] = node.fields;
  expect(canonicalJson({ f: field.field, n: field.node, t: field.issued_at_ms, v: field.value })).toBe(FACTS.field_payload);
  expect(factsRefusal(field, node.public_key_b64, node.node)).toBeNull();
});

test("a changed AgentFacts record is refused by the name it states", () => {
  expect(FACTS.refused.length).toBeGreaterThanOrEqual(10);
  for (const c of FACTS.refused) expect([c.name, factsRefusal(c.body, FACTS.public_key_b64, c.at_node)]).toEqual([c.name, c.expect]);
});

test("only a pinned key tells whose an AgentFacts record is", () => {
  // Another key's holder states this node and this fleet. Its signatures are good; only a key the reader had before it
  // fetched refuses them.
  const { document, board } = FACTS.another_signer;
  const [entry] = board.nodes;
  const [field] = entry.fields;
  expect([document.fleet, field.fleet, entry.node, field.node]).toEqual([FACTS.fleet, FACTS.fleet, FACTS.node, FACTS.node]);
  expect(document.document.id).toBe(JSON.parse(FACTS.document_served).document.id);
  expect(factsRefusal(document, document.public_key_b64)).toBeNull();
  expect(factsRefusal(field, entry.public_key_b64, entry.node)).toBeNull();
  expect(factsRefusal(document, FACTS.public_key_b64)).toBe("key_hint");
  expect(factsRefusal(field, FACTS.public_key_b64, entry.node)).toBe("key_hint");
});
