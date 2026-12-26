/**
 * The signing envelope's golden vectors (`tests/fixtures/sig-v3/`, `docs/reference/signatures.md`): the signed bytes
 * rebuilt in TypeScript from their fields, OpenSSL's signatures checked, and every changed vector refused by the name it
 * states. The Rust and Python tests read the same files. The SDK has no public function for this form yet; the builder
 * below is the test's own.
 *
 * Node checks ML-DSA from version 24 on. On an older one the ML-DSA half of a pair is not checked here: its Ed25519 half
 * is, over bytes that name both, and the cases that only the ML-DSA half tells apart are left to the other two suites.
 */
import { createHash, createPrivateKey, createPublicKey, sign, verify, KeyObject } from "node:crypto";
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";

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
  if (suite === P256) return verify("sha256", message, publicKey(SPKI.p256, raw), sig) ? null : "signature";
  const ed = publicKey(SPKI.ed25519, raw.subarray(0, 32));
  if (suite === ED25519) return verify(null, message, ed, sig) ? null : "signature";
  const first = verify(null, message, ed, sig.subarray(0, 64));
  const second = checksMlDsa ? verify(null, message, publicKey(SPKI.mlDsa65, raw.subarray(32)), sig.subarray(64)) : first;
  if (first && second) return null;
  if (first !== second) return first ? "pair_ml_dsa_half" : "pair_ed25519_half";
  return verify(null, message, ed, sig.subarray(3309)) ? "pair_halves_swapped" : "signature";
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
