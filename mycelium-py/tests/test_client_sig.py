"""The client-signature vector (identity-and-lifecycle I1, D1′), shared with the gateway's Rust tests and the
TypeScript SDK: the payload rebuilt from its inputs, and the signature the seed's key makes over it."""

from __future__ import annotations

import base64
import hashlib
import json
from pathlib import Path

import pytest

from mycelium.client_sig import ClientSigner, canonical_json, client_signature_payload, mcp_binding, signed_bytes

VECTOR = json.loads((Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "cs" / "vector.json").read_text())
FLEET = VECTOR["fleet_id_hex"]


def _verify_consent(key, v: dict, signed: dict, payload: bytes) -> None:
    """``signed`` as a node reads it: ``grant/decision-consent`` over ``payload``, for the vector's fleet."""
    from cryptography.hazmat.primitives import hashes
    from cryptography.hazmat.primitives.asymmetric import ec

    point = bytes.fromhex(v["graded"]["consent"]["point_hex"])
    carried = base64.b64decode(signed["sig"])
    assert carried[:9] == b"\x02" + hashlib.sha256(b"mycelium/key/v3\0\x02" + point).digest()[:8] and signed["f"] == v["fleet_id_hex"]
    key.verify(carried[9:], signed_bytes("grant/decision-consent", v["fleet_id_hex"], point, payload), ec.ECDSA(hashes.SHA256()))


def test_a_signer_signs_for_one_fleet_and_says_where_its_id_is():
    key, file = bytes.fromhex(VECTOR["seed_hex"]), {"schema": "mycelium.client/1", "principal": VECTOR["principal"], "fleet_id": FLEET}
    signer = ClientSigner.from_client_file(key, json.dumps(file), instance=int(VECTOR["instance_hex"], 16))
    digest = mcp_binding("weather.forecast", VECTOR["arguments"])[2]
    at = {"issued_at_ms": VECTOR["issued_at_ms"], "counter": VECTOR["counter"]}
    assert signer.sign("tools/call", VECTOR["resource"], digest, **at) == VECTOR["meta"]
    elsewhere = ClientSigner(key, VECTOR["principal"], "ab" * 32, instance=signer.instance).sign("tools/call", VECTOR["resource"], digest, **at)
    assert elsewhere["cs"]["f"] == "ab" * 32 and elsewhere["cs"]["sig"] != VECTOR["meta"]["cs"]["sig"], "the fleet is in the signature"
    for no_fleet in (None, "", "fleet", FLEET.upper(), FLEET[:-1], "0" * 64):
        with pytest.raises(ValueError, match="mycelium tls issue --client"):
            ClientSigner(key, VECTOR["principal"], no_fleet)
        with pytest.raises(ValueError, match="mycelium tls issue --client"):
            ClientSigner.from_client_file(key, json.dumps({**file, "fleet_id": no_fleet}))
    for wrong in ({"schema": "another"}, {"principal": ""}, {"principal": "consent:fleet/richard"}, {"principal": "token:/forecaster"}, {"principal": "token:fleet"}):
        with pytest.raises(ValueError, match="mycelium tls issue --client"):
            ClientSigner.from_client_file(key, json.dumps({**file, **wrong}))


def test_the_payload_is_the_vectors():
    op, res, digest = mcp_binding("weather.forecast", VECTOR["arguments"])
    assert (op, res, digest.hex()) == (VECTOR["operation"], "tool:weather.forecast", VECTOR["arguments_digest_hex"])
    msg = client_signature_payload(
        VECTOR["principal"], op, VECTOR["resource"], digest,
        VECTOR["issued_at_ms"], int(VECTOR["instance_hex"], 16), VECTOR["counter"],
    )
    assert msg.hex() == VECTOR["payload_hex"]


def test_the_signer_produces_the_vectors_cs_and_cn():
    signer = ClientSigner(bytes.fromhex(VECTOR["seed_hex"]), VECTOR["principal"], FLEET, instance=int(VECTOR["instance_hex"], 16))
    _, res, digest = mcp_binding("weather.forecast", VECTOR["arguments"])
    meta = signer.sign("tools/call", VECTOR["resource"], digest, issued_at_ms=VECTOR["issued_at_ms"], counter=VECTOR["counter"])
    assert meta == VECTOR["meta"]
    assert base64.b64decode(meta["cs"]["k"]) == base64.b64decode(VECTOR["verifying_key_b64"])


def test_each_call_takes_the_next_counter_and_processes_draw_different_instances():
    a = ClientSigner(bytes(range(1, 33)), "token:fleet/forecaster", FLEET)
    b = ClientSigner(bytes(range(1, 33)), "token:fleet/forecaster", FLEET)
    d = bytes(32)
    assert [a.sign("tools/call", "tool:x", d)["cn"]["c"] for _ in range(3)] == [0, 1, 2]
    assert a.instance != b.instance


def test_the_canonical_arguments_are_the_same_in_every_language():
    # #742's review, finding 1: RFC 8785, as the gateway and the TypeScript SDK compute it.
    from mycelium.client_sig import canonical_json, client_arguments_digest

    for case in VECTOR["canonical_cases"]:
        assert canonical_json(case["arguments"]) == case["canonical"], case["arguments"]
        assert client_arguments_digest(case["arguments"]).hex() == case["digest_hex"], case["arguments"]


def test_an_integer_beyond_2_53_is_refused_by_the_signer():
    # #742's confirm round, finding 1: RFC 8785 cannot bind such an integer exactly; send large ids as strings.
    import pytest

    from mycelium.client_sig import mcp_binding

    for text in VECTOR["unsafe_integer_cases"]:
        with pytest.raises(ValueError):
            mcp_binding("weather.forecast", json.loads(text))
    for text in VECTOR["safe_integer_cases"]:
        mcp_binding("weather.forecast", json.loads(text))


def test_a_name_holding_an_at_sign_is_bound_whole():
    # #745's confirm round: the resource is signed whole, so a tool named `weather@v2` is not `weather`.
    c = VECTOR["at_case"]
    op, res, digest = mcp_binding(c["name"], c["arguments"])
    assert (res, digest.hex()) == (c["resource"], c["arguments_digest_hex"])
    msg = client_signature_payload(VECTOR["principal"], op, res, digest, VECTOR["issued_at_ms"], int(VECTOR["instance_hex"], 16), VECTOR["counter"])
    assert msg.hex() == c["payload_hex"]
    signer = ClientSigner(bytes.fromhex(VECTOR["seed_hex"]), VECTOR["principal"], FLEET, instance=int(VECTOR["instance_hex"], 16))
    assert signer.sign(op, res, digest, issued_at_ms=VECTOR["issued_at_ms"], counter=VECTOR["counter"])["cs"]["sig"] == c["signature"]
    _, plain, _ = mcp_binding("weather", c["arguments"])
    assert client_signature_payload(VECTOR["principal"], op, plain, digest, VECTOR["issued_at_ms"], 1, 0) != client_signature_payload(VECTOR["principal"], op, res, digest, VECTOR["issued_at_ms"], 1, 0)


def test_rfc_8785_writes_every_sampled_double_as_ecmascript_does():
    # #750's review, item 1: the shared fixture of ECMAScript's Number::toString, ties included.
    import struct
    fx = json.loads((Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "cs" / "es_numbers.json").read_text())
    wrong = [c for c in fx["cases"] if canonical_json(struct.unpack(">d", bytes.fromhex(c[0]))[0]) != c[1]]
    assert not wrong, wrong[:3]


def test_the_decision_vector_is_the_same_in_every_language():
    # Identity-and-lifecycle I3: the grant-decision signature, pinned for Rust, jest and pytest.
    from mycelium.client_sig import grant_decision_payload
    v = json.loads((Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "decision" / "vector.json").read_text())
    signer = ClientSigner(bytes.fromhex(v["seed_hex"]), v["decider"], v["fleet_id_hex"])
    for case in v["cases"]:
        msg = grant_decision_payload(v["decider"], v["node"], v["agent"], case["request"], case["decision"], case["ttl_secs"], case["reason"], v["t"])
        assert msg.hex() == case["payload_hex"], case
        signed = signer.sign_grant_decision(v["node"], v["agent"], case["request"], case["decision"],
                                            ttl_secs=case["ttl_secs"], reason=case["reason"], issued_at_ms=v["t"])
        assert signed == case["signed"], case


def test_the_graded_decision_vector_is_the_same_in_every_language():
    # Identity-and-lifecycle I7: the grade inside the signed payload. A service naming `service` (Ed25519, reproduced
    # exactly), and a consent principal's P-256 decisions (ECDSA is randomised, so each pinned signature is verified).
    import base64

    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.primitives.asymmetric import ec

    from mycelium.client_sig import grant_decision_payload

    v = json.loads((Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "decision" / "vector.json").read_text())
    graded = v["graded"]
    signer = ClientSigner(bytes.fromhex(v["seed_hex"]), v["decider"], v["fleet_id_hex"])
    for case in graded["service"]:
        msg = grant_decision_payload(v["decider"], v["node"], v["agent"], case["request"], case["decision"], case["ttl_secs"], case["reason"], v["t"], case["grade"])
        assert msg.hex() == case["payload_hex"], case
        signed = signer.sign_grant_decision(v["node"], v["agent"], case["request"], case["decision"],
                                            ttl_secs=case["ttl_secs"], reason=case["reason"], issued_at_ms=v["t"], grade=case["grade"])
        assert signed == case["signed"], case
    consent = graded["consent"]
    point = bytes.fromhex(consent["point_hex"])
    key = ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), point)
    assert len(consent["cases"]) == 3 and {c["grade"] for c in consent["cases"]} == {"os_presence(macos, unbound)", "tty", "recording"}
    for case in consent["cases"]:
        signed = case["signed"]
        assert signed["grade"] == case["grade"] and base64.b64decode(signed["k"]) == point, case
        msg = grant_decision_payload(consent["decider"], v["node"], v["agent"], case["request"], case["decision"], case["ttl_secs"], case["reason"], v["t"], case["grade"])
        assert msg.hex() == case["payload_hex"], case
        _verify_consent(key, v, signed, msg)
        # A relay altering the grade: the signature is over the grade it was signed with.
        for other in ("tty", "os_presence(macos, unbound)", "recording", "service", None):
            if other == case["grade"]:
                continue
            altered = grant_decision_payload(consent["decider"], v["node"], v["agent"], case["request"], case["decision"], case["ttl_secs"], case["reason"], v["t"], other)
            with pytest.raises(InvalidSignature):
                _verify_consent(key, v, signed, altered)


def test_the_shown_decision_vector_is_the_same_in_every_language():
    # Identity-and-lifecycle I7-S: what the decider saw, after the grade. A service naming the block (Ed25519,
    # reproduced exactly) and a consent principal's P-256 decisions (verified, and refused with any one field altered
    # or the block removed).
    import base64

    from cryptography.exceptions import InvalidSignature
    from cryptography.hazmat.primitives.asymmetric import ec

    from mycelium import shown_from_record
    from mycelium.client_sig import grant_decision_payload

    v = json.loads((Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "decision" / "vector.json").read_text())
    section = v["shown"]
    signer = ClientSigner(bytes.fromhex(v["seed_hex"]), v["decider"], v["fleet_id_hex"])
    assert len(section["service"]) >= 3
    for case in section["service"]:
        sh = case["shown"]
        msg = grant_decision_payload(v["decider"], v["node"], v["agent"], case["request"], case["decision"], case["ttl_secs"], case["reason"], v["t"], case["grade"], sh)
        assert msg.hex() == case["payload_hex"], case
        record = {"tool": sh["tool"], "resource": sh["resource"], "arguments_digest": sh["arguments_digest"], "expires_at_ms": sh["request_expires_at_ms"]}
        assert shown_from_record(record) == sh
        signed = signer.sign_grant_decision(v["node"], v["agent"], case["request"], case["decision"], ttl_secs=case["ttl_secs"],
                                            reason=case["reason"], issued_at_ms=v["t"], shown=shown_from_record(record))
        assert signed == case["signed"], case
    consent = section["consent"]
    key = ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), bytes.fromhex(v["graded"]["consent"]["point_hex"]))
    for case in consent["cases"]:
        signed, sh = case["signed"], case["shown"]
        args = (consent["decider"], v["node"], v["agent"], case["request"], case["decision"], case["ttl_secs"], case["reason"], v["t"], case["grade"])
        msg = grant_decision_payload(*args, sh)
        assert msg.hex() == case["payload_hex"] and signed["shown"] == sh, case
        _verify_consent(key, v, signed, msg)
        for field, value in (("tool", sh["tool"] + "x"), ("resource", sh["resource"] + "x"), ("arguments_digest", sh["arguments_digest"].upper()),
                             ("request_expires_at_ms", sh["request_expires_at_ms"] + 1)):
            with pytest.raises(InvalidSignature):
                _verify_consent(key, v, signed, grant_decision_payload(*args, {**sh, field: value}))
        with pytest.raises(InvalidSignature):
            _verify_consent(key, v, signed, grant_decision_payload(*args))


def test_a_signer_naming_the_block_names_service_and_never_on_a_revocation():
    signer = ClientSigner(bytes(range(32)), "token:fleet/treasurer", FLEET)
    sh = {"tool": "t", "resource": "tool:t@n", "arguments_digest": "ab", "request_expires_at_ms": 9}
    assert signer.sign_grant_decision("n", "a", "r", "issue", issued_at_ms=1, shown=sh)["grade"] == "service"
    with pytest.raises(ValueError):
        signer.sign_grant_decision("n", "a", "r", "revoke", issued_at_ms=1, shown=sh)
    with pytest.raises(ValueError):
        signer.sign_grant_decision("n", "a", "r", "issue", issued_at_ms=1, shown={**sh, "request_expires_at_ms": "9"})


def test_a_service_signer_names_the_grade_service_or_none():
    # I7: a ClientSigner's key is a client certificate's Ed25519 key; a consent grade is a consent key's.
    signer = ClientSigner(bytes(range(32)), "token:fleet/treasurer", FLEET)
    assert "grade" not in signer.sign_grant_decision("n", "a", "r", "issue", ttl_secs=60, issued_at_ms=1)
    assert signer.sign_grant_decision("n", "a", "r", "issue", ttl_secs=60, issued_at_ms=1, grade="service")["grade"] == "service"
    for grade in ("tty", "os_presence(macos, unbound)", "recording", ""):
        with pytest.raises(ValueError):
            signer.sign_grant_decision("n", "a", "r", "issue", ttl_secs=60, issued_at_ms=1, grade=grade)
