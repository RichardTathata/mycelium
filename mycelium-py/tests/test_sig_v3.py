"""The signing envelope's golden vectors (``tests/fixtures/sig-v3/``, ``docs/reference/signatures.md``): the signed
bytes rebuilt in Python from their fields, OpenSSL's signatures checked, and every changed vector refused by the name it
states. The Rust and TypeScript tests read the same files. The SDK has no public function for this form yet; the
builder below is the test's own."""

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
from cryptography.hazmat.primitives.asymmetric.mldsa import MLDSA65PublicKey

VECTORS = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "sig-v3"
FILES = {f["domain"]: f for f in (json.loads(p.read_text()) for p in sorted(VECTORS.glob("*.json")))}
ED25519, P256, PAIR = 1, 2, 3


def key_id(suite: int, public: bytes) -> bytes:
    return hashlib.sha256(b"mycelium/key/v3\0" + bytes([suite]) + public).digest()


def signed_bytes(suite: int, domain: str, scope_kind: int, scope_id: bytes, key: bytes, payload: bytes) -> bytes:
    name = domain.encode("ascii")
    head = b"mycelium/sig/v3\0" + bytes([suite, len(name)]) + name + bytes([scope_kind]) + scope_id + key
    return head + struct.pack("<Q", len(payload)) + payload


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
        point = ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), public)
        return None if holds(point.verify, sig, message, ec.ECDSA(hashes.SHA256())) else "signature"
    ed = Ed25519PublicKey.from_public_bytes(public[:32])
    if suite == ED25519:
        return None if holds(ed.verify, sig, message) else "signature"
    first = holds(ed.verify, sig[:64], message)
    second = holds(MLDSA65PublicKey.from_public_bytes(public[32:]).verify, sig[64:], message)
    if first and second:
        return None
    if first != second:
        return "pair_ml_dsa_half" if first else "pair_ed25519_half"
    return "pair_halves_swapped" if holds(ed.verify, sig[3309:], message) else "signature"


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
