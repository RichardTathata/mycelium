"""A client's own signature on a gateway call — ``cs`` and ``cn`` (identity-and-lifecycle I1, decision D1′).

A service holding a client certificate (``mycelium tls issue --client <name> --issuer <issuer>``) signs each
``tools/call`` or A2A send with the certificate's key and sends the result in ``params._meta``; the provider that runs
the call checks it — the signature, that the key is the principal's current one, that it covers this call's
operation, resource and arguments, and that its ``cn`` was not seen before.

Every signature here is for **one fleet**, whose id ``mycelium tls issue --client`` writes, with the principal, in the
public file ``client-<issuer>-<name>.json`` beside the certificate (:meth:`ClientSigner.from_client_file`). Take the id
from there and never from a gateway: a gateway that names the fleet could have the client sign for another one.

What a call's signature states is :func:`client_signature_payload`, and :func:`signed_bytes` puts it in the signing
envelope (``docs/reference/signatures.md``) as ``call/client``; ``tests/fixtures/cs/vector.json`` pins both, and the
gateway's Rust tests and the TypeScript SDK check it too. Signing needs the optional ``cryptography`` dependency
(``pip install mycelium-py[sign]``); building the payload does not.

The same key proves **possession of a grant held by the client** (``POST /gateway/grants/request``):
:meth:`ClientSigner.prove_possession` signs :func:`possession_payload`, as ``mandate/possession``, over the grant's
:func:`mandate_canonical_bytes` and the call's :func:`~mycelium.a2a.mandate_request_bytes`, pinned by
``tests/fixtures/possession/vector.json``, which the gateway's Rust tests and the TypeScript SDK check too.
"""

from __future__ import annotations

import hashlib
import os
import re
import struct
import threading
import time
from typing import Any, Dict, Optional, Tuple


_ED25519 = 1


def _suite(public_key: bytes) -> bytes:
    if len(public_key) not in (32, 65):
        raise ValueError("a public key is 32 bytes (Ed25519) or an uncompressed P-256 point of 65")
    return bytes([_ED25519 if len(public_key) == 32 else 2])


def _key_id(public_key: bytes) -> bytes:
    return hashlib.sha256(b"mycelium/key/v3\0" + _suite(public_key) + public_key).digest()


def _fleet(fleet_id: str) -> bytes:
    if not isinstance(fleet_id, str) or len(fleet_id) != 64 or any(c not in "0123456789abcdef" for c in fleet_id) or set(fleet_id) == {"0"}:
        raise ValueError(
            "a client signs for one fleet: fleet_id is the 64 lowercase hex digits that `mycelium tls issue --client` "
            "writes in client-<issuer>-<name>.json beside the certificate"
        )
    return bytes.fromhex(fleet_id)


def signed_bytes(domain: str, fleet_id: str, public_key: bytes, payload: bytes) -> bytes:
    """The bytes a signature in ``domain`` by ``public_key`` is made over: the signing envelope of ``docs/reference/signatures.md``
    around ``payload``, for the fleet ``fleet_id``. ``call/client`` is a call's signature, ``mandate/possession`` a proof
    of possession and ``grant/decision-service`` a decision's (``grant/decision-consent`` a person's, by a P-256 key); one made in one domain
    verifies in no other."""
    name = domain.encode("ascii")
    return (b"mycelium/sig/v3\0" + _suite(public_key) + bytes([len(name)]) + name + b"\x01" + _fleet(fleet_id) + _key_id(public_key)
            + struct.pack("<Q", len(payload)) + payload)


def client_signature_payload(
    principal: str,
    operation: str,
    resource: str,
    digest: bytes,
    issued_at_ms: int,
    instance: int,
    counter: int,
) -> bytes:
    """What a client's signature on a call states: the principal, the operation and the resource, each a ``u32`` little-endian
    length and its UTF-8 bytes; the 32-byte arguments digest; then ``issued_at_ms``, ``instance`` and ``counter`` as
    ``u64`` little-endian. ``resource`` is the bare resource (``tool:{name}``, ``skill:{id}``), whole: a name holding
    ``@`` is bound in full, and no provider is named (one signature serves every provider of the tool)."""
    if len(digest) != 32:
        raise ValueError("the arguments digest is 32 bytes")
    out = bytearray()
    for part in (principal, operation, resource):
        b = part.encode("utf-8")
        out += struct.pack("<I", len(b)) + b
    out += digest
    out += struct.pack("<QQQ", issued_at_ms, instance, counter)
    return bytes(out)


def grant_decision_payload(
    decider: str,
    node: str,
    agent: str,
    request: str,
    decision: str,
    ttl_secs: Optional[int],
    reason: Optional[str],
    issued_at_ms: int,
    grade: Optional[str] = None,
    shown: Optional[Dict[str, Any]] = None,
) -> bytes:
    """What a decider's signature on a grant request states: the decider, the
    addressed node, the request's holder (a principal), the request id, the decision (``issue``, ``refuse`` or
    ``revoke``), an issue's ``ttl_secs`` in decimal (empty when absent) and the reason (empty when absent), each a
    ``u32`` little-endian length and its UTF-8 bytes; then ``issued_at_ms`` as a ``u64`` little-endian; then a byte, 1
    where ``grade`` is given and 0 where it is not, and the grade in the same form as the texts, empty where there is none;
    then a byte, 1 where ``shown`` is given and 0 where it is not, and for 1 its tool, resource and arguments digest and
    ``request_expires_at_ms`` as a ``u64``.

    ``shown`` is what the decider saw of the request: a dict with ``tool``, ``resource``, ``arguments_digest`` and
    ``request_expires_at_ms`` (:func:`shown_from_record`). It requires a grade: a node refuses a body naming one without a
    grade. Pinned by ``tests/fixtures/decision/vector.json``."""
    out = bytearray()
    ttl = "" if ttl_secs is None else str(int(ttl_secs))
    for part in (decider, node, agent, request, decision, ttl, reason or ""):
        _lp(out, part.encode("utf-8"))
    out += struct.pack("<Q", issued_at_ms)
    out.append(grade is not None)
    _lp(out, (grade or "").encode("utf-8"))
    out.append(shown is not None)
    if shown is not None:
        for part in (shown["tool"], shown["resource"], shown["arguments_digest"]):
            _lp(out, part.encode("utf-8"))
        out += struct.pack("<Q", int(shown["request_expires_at_ms"]))
    return bytes(out)


def shown_from_record(record: Dict[str, Any]) -> Dict[str, Any]:
    """What a decision on ``record`` names of it (identity-and-lifecycle I7-S): a request record as
    ``grants_pending()`` lists it or ``grants_stream()`` reports it — its ``tool``, ``resource``,
    ``arguments_digest`` (the record's own string) and ``expires_at_ms`` as ``request_expires_at_ms``. The node the
    decision is addressed to compares each with its own record and refuses a difference by name
    (``decision_names_another_request``). Raises ``ValueError`` when one is absent or not of its type."""
    tool, resource, digest, expires = (record.get(f) for f in ("tool", "resource", "arguments_digest", "expires_at_ms"))
    if not all(isinstance(v, str) for v in (tool, resource, digest)) or not isinstance(expires, int) or isinstance(expires, bool):
        raise ValueError("a request record names tool, resource and arguments_digest (strings) and expires_at_ms (an integer)")
    return {"tool": tool, "resource": resource, "arguments_digest": digest, "request_expires_at_ms": expires}


_MAX_SAFE_INTEGER = 2**53 - 1


def _es_number(x: Any) -> str:
    """ECMAScript's ``Number::toString``: the shortest round-trip digits, fixed notation for exponents in (-7, 21],
    exponent notation with an explicit sign otherwise. An int beyond ±2**53 is the double it rounds to."""
    import math
    from decimal import Decimal

    if isinstance(x, int) and not isinstance(x, bool):
        if abs(x) <= _MAX_SAFE_INTEGER:
            return str(x)
        x = float(x)
    if not math.isfinite(x):
        raise ValueError("JSON has no NaN or infinity")
    if x == 0:
        return "0"
    sign = "-" if x < 0 else ""
    t = Decimal(repr(abs(x))).as_tuple()
    digits = "".join(map(str, t.digits)).rstrip("0") or "0"
    exp = t.exponent + (len(t.digits) - len(digits))
    k = len(digits)
    n = k + exp
    if k <= n <= 21:
        body = digits + "0" * (n - k)
    elif 0 < n <= 21:
        body = digits[:n] + "." + digits[n:]
    elif -6 < n <= 0:
        body = "0." + "0" * (-n) + digits
    else:
        e = n - 1
        es = f"+{e}" if e >= 0 else f"-{-e}"
        body = (digits if k == 1 else digits[0] + "." + digits[1:]) + "e" + es
    return sign + body


def canonical_json(value: Any) -> str:
    """``value`` in the JSON Canonicalization Scheme (RFC 8785), as the gateway and the TypeScript SDK write it: no
    whitespace; object members sorted by their names' UTF-16 code units; strings escaped as ECMAScript's
    ``JSON.stringify`` does; numbers in ECMAScript's form (``0.00001``, ``1e+21``)."""
    import json

    if value is None:
        return "null"
    if value is True:
        return "true"
    if value is False:
        return "false"
    if isinstance(value, (int, float)):
        return _es_number(value)
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, (list, tuple)):
        return "[" + ",".join(canonical_json(v) for v in value) + "]"
    if isinstance(value, dict):
        keys = sorted(value, key=lambda k: k.encode("utf-16-be"))
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + canonical_json(value[k]) for k in keys) + "}"
    raise TypeError(f"not JSON: {type(value).__name__}")


def client_arguments_digest(arguments: Any) -> bytes:
    """SHA-256 of ``arguments``' canonical form (:func:`canonical_json`) — what a client signature binds."""
    return hashlib.sha256(canonical_json(arguments).encode("utf-8")).digest()


def holds_unsafe_integer(value: Any) -> bool:
    """Does ``value`` hold, at any depth, an integral number outside ±(2**53 - 1)? RFC 8785 writes it as the nearest
    double, so a signature could not tell it from its neighbour: such a call is refused, at the signer and the
    provider. Send large ids as strings."""
    if isinstance(value, bool):
        return False
    if isinstance(value, int):
        return abs(value) > _MAX_SAFE_INTEGER
    if isinstance(value, float):
        return value.is_integer() and abs(value) > _MAX_SAFE_INTEGER
    if isinstance(value, (list, tuple)):
        return any(holds_unsafe_integer(v) for v in value)
    if isinstance(value, dict):
        return any(holds_unsafe_integer(v) for v in value.values())
    return False


def mcp_binding(name: str, arguments: Dict[str, Any]) -> Tuple[str, str, bytes]:
    """What a ``tools/call`` of ``name`` signs: ``("tools/call", "tool:{name}", digest(arguments))``. Raises
    ``ValueError`` for arguments holding an integer outside ±(2**53 - 1) (:func:`holds_unsafe_integer`)."""
    if holds_unsafe_integer(arguments):
        raise ValueError("an integer outside +-(2^53 - 1) cannot be bound exactly by a client signature: send it as a string")
    return "tools/call", f"tool:{name}", client_arguments_digest(arguments)


def a2a_binding(skill_id: str, text: str) -> Tuple[str, str, bytes]:
    """What an A2A send of ``text`` to ``skill_id`` signs: ``("skill.invoke", "skill:{id}", digest({"text": text}))``."""
    return "skill.invoke", f"skill:{skill_id}", client_arguments_digest({"text": text})


def _lp(out: bytearray, b: bytes) -> None:
    out += struct.pack("<I", len(b)) + b


def mandate_canonical_bytes(mandate: Dict[str, Any]) -> bytes:
    """What the signature of a mandate's establishing authority states, inside the signing envelope — the gateway's ``Mandate::canonical_bytes``: the tag
    ``mycelium.mandate/grant/1``, ``holder``, ``established_by``, ``purpose`` and ``scope`` each as a ``u32``
    little-endian length and its UTF-8 bytes; the number of ``operations`` as a ``u32`` and each operation so; then
    ``epoch`` as a ``u64``, ``term`` length-prefixed, ``valid_from_ms`` and ``valid_until_ms`` as ``u64``, all
    little-endian. ``mandate`` is the ``"mandate"`` of a grant as the gateway returns it."""
    out = bytearray()
    _lp(out, b"mycelium.mandate/grant/1")
    for field in ("holder", "established_by", "purpose", "scope"):
        _lp(out, str(mandate[field]).encode("utf-8"))
    ops = list(mandate["operations"])
    out += struct.pack("<I", len(ops))
    for op in ops:
        _lp(out, str(op).encode("utf-8"))
    out += struct.pack("<Q", int(mandate["epoch"]))
    _lp(out, str(mandate["term"]).encode("utf-8"))
    out += struct.pack("<QQ", int(mandate["valid_from_ms"]), int(mandate["valid_until_ms"]))
    return bytes(out)


def mandate_digest(mandate: Dict[str, Any]) -> bytes:
    """SHA-256 of :func:`mandate_canonical_bytes`."""
    return hashlib.sha256(mandate_canonical_bytes(mandate)).digest()


def possession_payload(mandate: Dict[str, Any], request: bytes) -> bytes:
    """What a grant's holder signs to prove possession for one call: the
    grant's :func:`mandate_digest`, then ``request`` (:func:`~mycelium.a2a.mandate_request_bytes`) as a ``u32``
    little-endian length and its bytes."""
    out = bytearray(mandate_digest(mandate))
    _lp(out, request)
    return bytes(out)


class ClientSigner:
    """A service's signer: its client certificate's Ed25519 key and principal (``token:{issuer}/{name}``), the fleet it
    signs for, an instance id drawn once from ``os.urandom``, and a counter. Two processes under one certificate draw different
    instance ids, so their counters never collide.

    ``key`` is the PEM of the key ``mycelium tls issue --client`` wrote, or its 32-byte seed. ``fleet_id`` is the id in
    the file it wrote beside it, and :meth:`from_client_file` reads both the principal and the id from there.
    """

    @classmethod
    def from_client_file(cls, key: bytes, client_file: str, *, instance: Optional[int] = None) -> "ClientSigner":
        """A signer from ``client_file``, the text of the ``client-<issuer>-<name>.json`` that ``mycelium tls issue
        --client`` writes beside ``key``: it names the principal and the fleet. Raises ``ValueError`` for any other text."""
        import json

        file = json.loads(client_file)
        principal = file.get("principal") if isinstance(file, dict) and file.get("schema") == "mycelium.client/1" else None
        if not isinstance(principal, str) or not re.fullmatch(r"token:[^/]+/.+", principal):
            raise ValueError("not a service's client-<issuer>-<name>.json, which `mycelium tls issue --client` writes")
        return cls(key, principal, file.get("fleet_id"), instance=instance)

    def __init__(self, key: bytes, principal: str, fleet_id: str, *, instance: Optional[int] = None) -> None:
        _fleet(fleet_id)
        try:
            from cryptography.hazmat.primitives import serialization
            from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
        except ImportError as e:  # pragma: no cover - exercised only without the extra
            raise ImportError("client signatures need the optional dependency: pip install 'mycelium-py[sign]'") from e
        if len(key) == 32:
            self._key = Ed25519PrivateKey.from_private_bytes(key)
        else:
            loaded = serialization.load_pem_private_key(key, password=None)
            if not isinstance(loaded, Ed25519PrivateKey):
                raise ValueError("a client certificate's key is Ed25519")
            self._key = loaded
        self._raw = self._key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        self.principal = principal
        self.fleet_id = fleet_id
        self.instance = instance if instance is not None else int.from_bytes(os.urandom(8), "big")
        self._counter = 0
        # Taken under a lock, so two threads never sign with one counter — a free-threaded build has no GIL to lean on,
        # and a repeated counter is refused at the provider as a replay.
        self._counter_lock = threading.Lock()

    def _sign(self, domain: str, payload: bytes) -> str:
        """``payload`` signed in ``domain`` for this signer's fleet, as a record carries it."""
        import base64

        sig = self._key.sign(signed_bytes(domain, self.fleet_id, self._raw, payload))
        return base64.b64encode(bytes([_ED25519]) + _key_id(self._raw)[:8] + sig).decode()

    def sign_tools_call(self, name: str, arguments: Dict[str, Any]) -> Dict[str, Any]:
        """Sign a ``tools/call`` of ``name`` (:func:`mcp_binding`, which refuses an unsafe integer)."""
        op, res, digest = mcp_binding(name, arguments)
        return self.sign(op, res, digest)

    def prove_possession(self, grant: Dict[str, Any], operation: str, resource: str, arguments: Any) -> Dict[str, Any]:
        """Present ``grant`` — held by this signer's principal — for one call: ``{"grant": grant, "possession":
        proof}``, to send as ``params._meta.mandate``. The proof binds the grant, the operation, the resource before
        ``@`` and the call's arguments by the gateway's mandate digest (:func:`~mycelium.a2a.arguments_digest`), so
        it is good for this call alone. Raises ``ValueError`` for a grant another principal holds, and for arguments
        holding an integer outside ±(2**53 - 1), which the RFC 8785 digest cannot bind exactly (identity-and-lifecycle
        I3) — send such a number as a string.
        """
        from .a2a import arguments_digest, mandate_request_bytes

        mandate = grant["mandate"]
        if mandate.get("holder") != self.principal:
            raise ValueError(f"the grant is held by {mandate.get('holder')!r}, not {self.principal!r}")
        request = mandate_request_bytes(operation, resource, arguments_digest(arguments))
        return {"grant": grant, "possession": self._sign("mandate/possession", possession_payload(mandate, request))}

    def sign_grant_decision(self, node: str, agent: str, request: str, decision: str, *,
                            ttl_secs: Optional[int] = None, reason: Optional[str] = None,
                            issued_at_ms: Optional[int] = None, grade: Optional[str] = None,
                            shown: Optional[Dict[str, Any]] = None) -> Dict[str, Any]:
        """Sign an answer to the grant request ``request`` held by ``agent`` (a principal, as the pending list's
        ``agent`` names it), addressed to the node ``node`` (its id, as ``GET /health`` reports it): ``decision`` is
        ``"issue"`` (with ``ttl_secs``), ``"refuse"`` or ``"revoke"`` (with ``reason``). Returns the decision body's
        ``signed`` field; the node it is addressed to records this signer as the decision's actor, whoever carries it
        (identity-and-lifecycle I3).

        ``grade`` (identity-and-lifecycle I7): a service's decision is recorded ``service`` whether or not it names
        one, and ``"service"`` is the only grade this signer may name — its key is a client certificate's Ed25519
        key, never a consent key.

        ``shown`` (identity-and-lifecycle I7-S): what this signer saw of the request (:func:`shown_from_record`),
        signed after the grade — which is then ``"service"``, named or not. A gateway refuses an issue or
        refusal naming no block by default (``decision_names_nothing``). A revocation names no block."""
        import base64

        if decision not in ("issue", "refuse", "revoke"):
            raise ValueError('decision must be "issue", "refuse" or "revoke"')
        if grade is not None and grade != "service":
            raise ValueError('a service signer names the grade "service" or none: a consent grade is a consent key\'s')
        if shown is not None:
            if decision == "revoke":
                raise ValueError("a revocation names the grant at its path, not what was shown")
            shown = shown_from_record({**shown, "expires_at_ms": shown.get("request_expires_at_ms")})
            grade = "service"
        t = issued_at_ms if issued_at_ms is not None else int(time.time() * 1000)
        payload = grant_decision_payload(self.principal, node, agent, request, decision, ttl_secs, reason, t, grade, shown)
        signed = {
            "f": self.fleet_id,
            "decider": self.principal,
            "node": node,
            "agent": agent,
            "request": request,
            "t": t,
            "k": base64.b64encode(self._raw).decode(),
            "sig": self._sign("grant/decision-service", payload),
        }
        if grade is not None:
            signed["grade"] = grade
        if shown is not None:
            signed["shown"] = shown
        return signed

    def sign(self, operation: str, resource: str, digest: bytes, *, issued_at_ms: Optional[int] = None,
             counter: Optional[int] = None) -> Dict[str, Any]:
        """Sign one call; returns ``{"cs": …, "cn": …}`` to merge into ``params._meta``. Each call takes the next
        counter unless one is given. ``resource`` is the **bare** resource — ``tool:x``, never ``tool:x@node`` — as
        :func:`mcp_binding` and :func:`a2a_binding` return it: the signature binds it whole."""
        import base64

        t = issued_at_ms if issued_at_ms is not None else int(time.time() * 1000)
        if counter is None:
            with self._counter_lock:
                counter, self._counter = self._counter, self._counter + 1
        payload = client_signature_payload(self.principal, operation, resource, digest, t, self.instance, counter)
        return {
            "cs": {"f": self.fleet_id, "k": base64.b64encode(self._raw).decode(), "sig": self._sign("call/client", payload)},
            "cn": {"t": t, "i": f"{self.instance:016x}", "c": counter},
        }
