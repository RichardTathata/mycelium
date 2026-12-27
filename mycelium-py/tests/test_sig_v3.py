"""The signing envelope's golden vectors (``tests/fixtures/sig-v3/``, ``docs/reference/signatures.md``): the signed
bytes rebuilt in Python from their fields, OpenSSL's signatures checked, and every changed vector refused by the name it
states. The Rust and TypeScript tests read the same files. The SDK has no public function for this form yet; the
builder and the verifier below are the test's own.

A library's ordinary Ed25519 ``verify`` accepts signatures Mycelium refuses, so ``ed25519_holds`` makes the other checks
of the reference itself. One it does not make: a key with a part of small order (``mixed_order``) needs curve arithmetic,
and only the Rust test refuses those."""

from __future__ import annotations

import base64
import hashlib
import json
import struct
from pathlib import Path

import pytest
from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey
from cryptography.hazmat.primitives.asymmetric.utils import decode_dss_signature
from cryptography.hazmat.primitives.asymmetric.mldsa import MLDSA65PublicKey

from mycelium import canonical_json, holds_unsafe_integer

VECTORS = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "sig-v3"
FILES = {f["domain"]: f for f in (json.loads(p.read_text()) for p in sorted(VECTORS.glob("*.json")))}
ED25519, P256, PAIR = 1, 2, 3


def key_id(suite: int, public: bytes) -> bytes:
    return hashlib.sha256(b"mycelium/key/v3\0" + bytes([suite]) + public).digest()


def signed_bytes(suite: int, domain: str, scope_kind: int, scope_id: bytes, key: bytes, payload: bytes) -> bytes:
    name = domain.encode("ascii")
    head = b"mycelium/sig/v3\0" + bytes([suite, len(name)]) + name + bytes([scope_kind]) + scope_id + key
    return head + struct.pack("<Q", len(payload)) + payload


P, L = 2**255 - 19, 2**252 + 27742317777372353535851937790883648493
P256_N = 0xFFFFFFFF00000000FFFFFFFFFFFFFFFFBCE6FAADA7179E84F3B9CAC2FC632551
KEYS = json.loads((VECTORS / "refused-keys" / "ed25519.json").read_text())
SMALL_ORDER = {bytes.fromhex(k["key_hex"]) for k in KEYS["refused"] if k["expect"] == "small_order"}


def ed25519_key_refusal(key: bytes) -> str | None:
    y, sign = int.from_bytes(key, "little") & (1 << 255) - 1, key[31] >> 7
    if y >= P or (sign and y in (1, P - 1)):
        return "encoding"
    return "small_order" if key in SMALL_ORDER else None


def ed25519_holds(key: bytes, sig: bytes, message: bytes) -> bool:
    """The library's check, and those it leaves out: a sound key, ``S`` below the order, an ``R`` not of small order."""
    if ed25519_key_refusal(key) or sig[:32] in SMALL_ORDER or int.from_bytes(sig[32:], "little") >= L:
        return False
    return holds(Ed25519PublicKey.from_public_bytes(key).verify, sig, message)


def holds(verify, *args) -> bool:
    try:
        verify(*args)
        return True
    except InvalidSignature:
        return False


def refusal(suite: int, message_for, public: bytes, carried: bytes) -> str | None:
    """Why ``carried`` is refused, by the names the Rust verifier uses, or ``None`` when it verifies."""
    if carried[0] not in (ED25519, P256, PAIR):
        return "suite_unknown"
    if len(carried) <= 9:
        return "signature_length"
    if carried[0] != suite:
        return "suite_unexpected"
    sig, key = carried[9:], key_id(suite, public)
    if suite == PAIR and len(sig) in (64, 3309):
        return "pair_half_missing"
    if suite == PAIR and len(sig) in (128, 6618):
        return "pair_half_repeated"
    if not {ED25519: len(sig) == 64, P256: 8 <= len(sig) <= 72, PAIR: len(sig) == 64 + 3309}[suite]:
        return "signature_length"
    if carried[1:9] != key[:8]:
        return "key_hint"
    message = message_for(key)
    if suite == P256:
        try:
            _, s = decode_dss_signature(sig)
        except ValueError:
            return "signature"
        if s > P256_N // 2:
            return "p256_high_s"
        point = ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), public)
        return None if holds(point.verify, sig, message, ec.ECDSA(hashes.SHA256())) else "signature"
    ed = public[:32]
    if suite == ED25519:
        return None if ed25519_holds(ed, sig, message) else "signature"
    first = ed25519_holds(ed, sig[:64], message)
    second = holds(MLDSA65PublicKey.from_public_bytes(public[32:]).verify, sig[64:], message)
    if first and second:
        return None
    if first != second:
        return "pair_ml_dsa_half" if first else "pair_ed25519_half"
    return "pair_halves_swapped" if ed25519_holds(ed, sig[3309:], message) else "signature"


def check(file: dict, payload: bytes, carried: bytes, **changed) -> str | None:
    domain = changed.get("domain", file["domain"])
    scope_id = bytes.fromhex(changed.get("scope_id_hex", file["scope_id_hex"]))
    return refusal(
        file["suite"],
        lambda key: signed_bytes(file["suite"], domain, file["scope_kind"], scope_id, key, payload),
        base64.b64decode(file["public_key"]),
        carried,
    )


def test_there_are_vectors_of_every_suite():
    assert {f["suite"] for f in FILES.values()} == {ED25519, P256, PAIR}
    assert len(FILES) > 30


@pytest.mark.parametrize("domain", FILES)
def test_the_bytes_and_the_signatures_are_the_vectors(domain):
    file = FILES[domain]
    public = base64.b64decode(file["public_key"])
    key = key_id(file["suite"], public)
    assert key.hex() == file["key_id_hex"]
    for vector in file["vectors"]:
        payload, carried = bytes.fromhex(vector["payload_hex"]), base64.b64decode(vector["signature"])
        message = signed_bytes(file["suite"], domain, file["scope_kind"], bytes.fromhex(file["scope_id_hex"]), key, payload)
        assert message.hex() == vector["signed_bytes_hex"]
        assert check(file, payload, carried) is None
        if "ed25519" in file["secret_hex"]:  # deterministic, alone and as half of a pair
            seed = Ed25519PrivateKey.from_private_bytes(bytes.fromhex(file["secret_hex"]["ed25519"]))
            assert seed.sign(message) == carried[9:73]


@pytest.mark.parametrize("domain", FILES)
def test_every_changed_vector_is_refused_by_name(domain):
    file = FILES[domain]
    carried = [base64.b64decode(v["signature"]) for v in file["vectors"]]
    for case in file["cases"]:
        payload = bytes.fromhex(case.get("payload_hex", file["vectors"][0]["payload_hex"]))
        pieces = case.get("carried", [{"at": 0, "len": len(carried[0])}])
        changed = b"".join(
            bytes.fromhex(p["hex"]) if "hex" in p else carried[p.get("of", 0)][p["at"] : p["at"] + p["len"]] for p in pieces
        )
        assert check(file, payload, changed, **{k: case[k] for k in ("domain", "scope_id_hex") if k in case}) == case["expect"], case["name"]


def test_a_key_that_is_not_sound_is_refused_by_name():
    assert ed25519_key_refusal(bytes.fromhex(KEYS["accepted_hex"])) is None
    checked = [k for k in KEYS["refused"] if k["expect"] != "mixed_order"]
    assert len(SMALL_ORDER) == 8 and len(checked) == 13
    for case in checked:
        assert ed25519_key_refusal(bytes.fromhex(case["key_hex"])) == case["expect"], case["name"]


# AgentFacts, read as docs/reference/signatures.md tells a reader outside the fleet to.
FACTS = json.loads((VECTORS.parent / "agentfacts" / "vector.json").read_text())


def facts_refusal(body: dict, public_key_b64: str, at_node: str | None = None) -> str | None:
    """Why an AgentFacts document, or with ``at_node`` the field that stood at that node's place, is refused."""
    if "fleet" not in body:
        return "not_this_form"
    if at_node is None:
        if body["domain"] != "facts/document":
            return "another_kind"
        domain, payload, carried = "facts/document", body["document"], body["signature_b64"]
    else:
        if body["node"] != at_node:
            return "another_node"
        domain, carried = "facts/field", body["signature"]
        payload = {"f": body["field"], "n": body["node"], "t": body["issued_at_ms"], "v": body["value"]}
    if holds_unsafe_integer(payload):
        return "unsafe_number"
    message, fleet = canonical_json(payload).encode(), bytes.fromhex(body["fleet"])
    why = refusal(ED25519, lambda key: signed_bytes(ED25519, domain, 2, fleet, key, message), base64.b64decode(public_key_b64), base64.b64decode(carried))
    if why is None and at_node is None and body["document"].get("certification", {}).get("publicKey", public_key_b64) != public_key_b64:
        return "another_key_named"
    return why


def test_an_agentfacts_document_and_a_board_are_checked_from_what_they_state():
    document = json.loads(FACTS["document_served"])
    assert canonical_json(document["document"]) == FACTS["document_payload"]
    assert facts_refusal(document, document["public_key_b64"]) is None
    board = json.loads(FACTS["board_served"])
    assert board["domain"] == "facts/field"
    [(node, field)] = [(n, f) for n in board["nodes"] for f in n["fields"]]
    assert canonical_json({"f": field["field"], "n": field["node"], "t": field["issued_at_ms"], "v": field["value"]}) == FACTS["field_payload"]
    assert facts_refusal(field, node["public_key_b64"], node["node"]) is None


@pytest.mark.parametrize("case", FACTS["refused"], ids=lambda c: c["name"])
def test_a_changed_agentfacts_record_is_refused_by_name(case):
    assert facts_refusal(case["body"], FACTS["public_key_b64"], case.get("at_node")) == case["expect"]


def test_only_a_pinned_key_tells_whose_an_agentfacts_record_is():
    """Another key's holder states this node and this fleet. Its signatures are good; only a key the reader had before it
    fetched refuses them."""
    pinned, other = FACTS["public_key_b64"], FACTS["another_signer"]
    document, [entry] = other["document"], other["board"]["nodes"]
    [field] = entry["fields"]
    assert document["fleet"] == field["fleet"] == FACTS["fleet"] and entry["node"] == field["node"] == FACTS["node"]
    assert document["document"]["id"] == json.loads(FACTS["document_served"])["document"]["id"]
    assert facts_refusal(document, document["public_key_b64"]) is None
    assert facts_refusal(field, entry["public_key_b64"], entry["node"]) is None
    assert facts_refusal(document, pinned) == facts_refusal(field, pinned, entry["node"]) == "key_hint"
