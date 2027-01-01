# Signatures: the envelope and the registry of domains

A signature in Mycelium's signing envelope says what it is about, whose fleet it belongs to and which key made it, all
inside the signed bytes. A signature made for one kind of record, one fleet or one key is refused as any other. This page
is the format. The code is [`mycelium-core/src/sig.rs`](../../mycelium-core/src/sig.rs); where the two differ, the code
is right.

> **Not built yet, for most records.** Signed in this form today are a gateway's
> [caller envelope](#what-a-caller-envelope-signs), its [window records and a door's use records](#what-a-nodes-own-call-and-grant-records-sign),
> [grants, revocation checkpoints and proofs of possession](#what-a-mandate-signs),
> [a client's calls and a supervisor's decisions](#what-a-client-and-a-supervisor-sign),
> the three `federation/` domains, `consensus/message`,
> the two `facts/` domains, the six `commitment/` domains,
> the five `knowledge/` domains and `rights/head` ([their payloads](#what-a-knowledge-record-signs)),
> `identity/revocation`, `ca/succession`, `ca/key-revocation`, `membership/removal`, `capability/policy`,
> `ca/key-endorsement` and an application's own data ([`sign_app`](#an-applications-own-data)). Each other kind moves to it
> in a change of its own, and until then is signed as before. The
> places that still sign by hand are listed in
> [`scripts/signature-sites-baseline.txt`](../../scripts/signature-sites-baseline.txt).

## The signed bytes

| Offset | Size | Field |
|---|---|---|
| 0 | 16 | `mycelium/sig/v3` and a zero byte |
| 16 | 1 | suite |
| 17 | 1 | `d`, the length of the domain name, 1 to 255 |
| 18 | `d` | domain name, ASCII |
| 18 + `d` | 1 | scope kind: `0` none, `1` fleet, `2` origin |
| 19 + `d` | 32 | scope id: zeros, the verifier's own fleet id, or the fleet id the record states |
| 51 + `d` | 32 | key id |
| 83 + `d` | 8 | `n`, the payload's length, little-endian |
| 91 + `d` | `n` | payload |

Every field has a fixed size or its length before it, so two different messages never have the same bytes. A payload's own
encoding must have that property too; each record's does or will.

The **key id** is `SHA-256("mycelium/key/v3" 0x00 ‖ suite ‖ public key bytes)`. The verifier computes it from the key it
chose, so a signature cannot be presented under another key.

**The fleet id** is written as 64 lowercase hex digits; `mycelium tls show` prints it, and in Rust
`"…".parse::<mycelium::sig::FleetId>()` reads it. It is `SHA-256("mycelium/fleet/v3" 0x00 ‖ Ed25519 key ‖ ML-DSA-65 key)` over the keys of the fleet's first CA. Every CA
certificate of the fleet carries it ([oid-arcs.md](oid-arcs.md#the-fleet-profile)), and a node reads it there.

## Suites

| Suite | Algorithms | Public key bytes | Signature bytes |
|---|---|---|---|
| `1` | Ed25519 | 32, raw | 64 |
| `2` | ECDSA over P-256 with SHA-256 | 65, the uncompressed X9.63 point | 8 to 71, DER with the low `s` |
| `3` | Ed25519 **and** ML-DSA-65 | 1984: Ed25519 (32), then ML-DSA-65 (1952) | 3373: Ed25519 (64), then ML-DSA-65 (3309) |

- **Ed25519 is verified strictly**, alone and in a pair ([the exact checks](#what-ed25519-checks)).
- **P-256 has two values of `s` that verify**, `s` and `n − s`. Only the lower one, at most half the group's order `n`,
  is made or accepted, in the one DER encoding of its integers. **A key store outside this library must do the same:** when
  the `s` it returns is above `n / 2`, replace it with `n − s` before carrying the signature. Do not count on the
  store doing it: aws-lc does not.
- **A pair is two signatures over the same bytes**, and those bytes name suite `3`. One half is therefore not a valid
  suite `1` signature, although the Ed25519 key may be one a node also uses alone.
- **ML-DSA-65** is FIPS 204's pure mode with an empty context. It comes from aws-lc-rs, the library a `tls` build already
  uses for its key exchange. A build without `tls` has none of this module, and nothing here changes which algorithms TLS
  offers or accepts.

### What Ed25519 checks

A public key, when it is read, alone or as half of a pair:

1. its `y` is below the field's prime `p`, and a point whose `x` is 0 has the sign bit clear;
2. it is a point on the curve;
3. it is not of small order (`small_order`);
4. it has no part of small order (`mixed_order`): it is in the subgroup of prime order `L`, as every key made from a seed is.

A signature `R ‖ S`:

1. `S` is below `L`;
2. `R` is a point, and not one of small order;
3. `[S]B − [k]A`, with `k` the SHA-512 of `R ‖ A ‖ message`, written out as 32 bytes, **is** the `R` that was carried. The
   equation is not multiplied by the cofactor.

**A library's ordinary `verify` accepts some signatures refused here.** OpenSSL's, and the plain one of the Rust library
Mycelium uses, accept an `R` of small order. An implementation that calls one makes the missing checks itself, or it will
accept a record every node refuses. The vectors hold a small-order `R`, an `R` with a part of small order (which only the
equation multiplied by the cofactor accepts) and an `S + L` for every domain with Ed25519, and
`refused-keys/ed25519.json` the keys. The Python and TypeScript tests make every check above but the fourth on the key.

## What a record carries

`suite (1) ‖ key hint (8) ‖ signature bytes`: in JSON one base64 string, standard alphabet with padding; in a binary
encoding, bytes. The key hint is the first 8 bytes of the key id.

The hint is not signed, so it is held to one value. The verifier starts from the keys it allows for the author the record
names, tries each of those whose id begins with the hint, 16 at most, and refuses the record when none does, even if
another allowed key would verify it. Nothing looks a key up by its hint.

**Signature bytes are not an identity.** ECDSA and ML-DSA sign the same bytes differently each time. De-duplicate
and check for replays on the payload.

## Refusals

The domain fixes one suite. The suite byte in a record chooses nothing; it can only be refused. Checks run in the order of
the table: the first three rows when the carried bytes are read, before a domain is known, and the rest when they are
verified. An empty value is `signature_length`.
With the `metrics` feature each refusal is counted by domain and name, as
[`mycelium_signatures_refused_total`](../operations/metrics.md).

| Name | Meaning |
|---|---|
| `signature_encoding` | not canonical base64 |
| `suite_unknown` | the suite byte names no suite |
| `signature_length` | a header and nothing after it, or longer than any pair with a half repeated |
| `suite_unexpected` | a suite, but not the domain's |
| `pair_half_missing`, `pair_half_repeated` | one half of a pair alone, or twice |
| `signature_length` | another length the suite does not have |
| `no_key` | the verifier holds no key for the author |
| `key_kind` | it holds keys, none of the domain's suite |
| `key_hint` | no allowed key's id begins with the hint |
| `p256_high_s` | a P-256 signature with the higher of the two values of `s`; whether it verifies is not looked at |
| `pair_ed25519_half`, `pair_ml_dsa_half` | that half does not verify and the other does |
| `pair_halves_swapped` | both halves, in the wrong order |
| `signature` | not this key's signature over these bytes: another payload, domain, scope, fleet or key |
| `too_many_keys` | 16 keys fit the hint, none verified, and there are more |

## The registry of domains

A domain names one kind of record. A name is never given another meaning, and a change of suite takes a new name.

**Fleet** scope: the verifier uses its own fleet's id. **Origin**: the record states its fleet, for a reader that may be
in none. **None**: the payload names whom it is for. In Rust the scope is part of the domain's type, so leaving out the
fleet does not compile.

| Domain | Suite | Scope |
|---|---|---|
| `ca/key-endorsement` | pair | fleet |
| `ca/key-revocation` | pair | fleet |
| `ca/succession` | pair | fleet |
| `identity/revocation` | pair | fleet |
| `membership/removal` | pair | fleet |
| `identity/role` | Ed25519 | fleet |
| `identity/process` | Ed25519 | fleet |
| `call/busy` | Ed25519 | fleet |
| `audit/record` | Ed25519 | fleet |
| `audit/checkpoint` | pair | fleet |
| `capability/policy` | pair | fleet |
| `consensus/message` | Ed25519 | fleet |
| `call/envelope` | Ed25519 | fleet |
| `call/client` | Ed25519 | fleet |
| `call/window` | Ed25519 | fleet |
| `grant/decision-service` | Ed25519 | fleet |
| `grant/decision-consent` | P-256 | fleet |
| `grant/use` | Ed25519 | fleet |
| `grant/refusal` | Ed25519 | fleet |
| `mandate/grant` | Ed25519 | fleet |
| `mandate/possession` | Ed25519 | fleet |
| `mandate/checkpoint` | Ed25519 | fleet |
| `federation/call` | Ed25519 | none |
| `federation/catalogue` | Ed25519 | none |
| `federation/descriptor` | Ed25519 | none |
| `knowledge/member-record` | Ed25519 | fleet |
| `knowledge/member-head` | Ed25519 | fleet |
| `knowledge/external-record` | Ed25519 | none |
| `knowledge/external-head` | Ed25519 | none |
| `knowledge/cohort` | Ed25519 | fleet |
| `rights/head` | Ed25519 | fleet |
| `facts/document` | Ed25519 | origin |
| `facts/field` | Ed25519 | origin |
| `commitment/announcement` | Ed25519 | fleet |
| `commitment/offer` | Ed25519 | fleet |
| `commitment/close` | Ed25519 | fleet |
| `commitment/award` | Ed25519 | fleet |
| `commitment/report` | Ed25519 | fleet |
| `commitment/assessment` | Ed25519 | fleet |
| `catalogue/entry` | pair | none |
| `catalogue/acceptance` | pair | none |
| `app/{name}` | Ed25519 | fleet |

### What a federation payload holds

The scope is *none*, because two domains are two fleets; whom the record is for is in the payload. A string or a key is a
`u32` little-endian length and its bytes, a time or a revision a `u64` little-endian, a list a `u32` count and its
strings.

| Domain | Payload, in order |
|---|---|
| `federation/call` | `mycelium.federation/call/2` · origin domain · **destination domain** · principal · export · issued at (ms) · expires at (ms) · `01` and the SHA-256 of the request body, or `00` for a request without one |
| `federation/catalogue` | `mycelium.federation/catalog/1` · the answering domain · **the partner it was filtered for** · policy revision · issued at (ms) · exports |
| `federation/descriptor` | `mycelium.federation/descriptor/1` · the domain · its public key · issued at (ms) · policy revision · exports |

A descriptor is for whoever reads it and names no reader.

### What a catalogue payload holds

The scope is *none*: a publisher's line is good in every fleet that trusts the key, and an acceptance names its fleets in the
payload. Integers are little-endian.

| Domain | Payload, in order |
|---|---|
| `catalogue/entry` | proposed (1 byte, 0 or 1) · kind (1) · content address (32) · size in bytes (8) · disk bytes (8) · memory bytes (8) · sequence (8) · issued at, Unix ms (8) · expires at, Unix ms (8) · the capability, encoded, to the end |
| `catalogue/acceptance` | the publisher's key id (32) · **the fleets it is for**: `00` for any, or `01`, a count of 1 to 64 (1 byte) and that many ids (32 each), ascending and without a repeat · the `catalogue/entry` payload |

A line carries the signer's public key beside the signature. A reader first asks whether it trusts that key's id. The one field
of a line outside its signature is the install estimate. A line with bytes after its end, or with an attribute that is NaN, is not read, and in the catalogue it counts only at the key
its own name and content address give.

### What a consensus payload holds

The encoded message, whose bytes `tests/fixtures/wire/13.txt` pins for each kind. A `consensus.*` signal carries it with the
signer's address and the signature. The reader allows the keys it trusts for the signer, and refuses a vote, a promise or a
proposal whose signer is not the node it names. The bytes hold no scope and no time, so a member can send a genuine message
again ([ledger](../operations/what-is-proven.md#signed-consensus-frame-replay)).

### What an audit payload holds

The record or the checkpoint in the fixed-width encoding: little-endian integers, a string or a list with its length first as 8 bytes, a hash as its 32 bytes.

| Domain | Payload, in order |
|---|---|
| `audit/record` | the node · seq (8) · HLC time (8) · principal · action · target · outcome · detail, if any · the hash of the record before it (32) |
| `audit/checkpoint` | the node · seq (8) · the hash of the record below it (32) · HLC time (8) · the root of the node's revocation list (32) · how many revocations are under it (8) |

A record's hash is SHA-256 of its payload, without the signature. **A good signature on a record says which key signed it, and not when**
([what a reader is told](../operations/audit.md#3-verifying-evidence)).

### What an AgentFacts payload holds

Both payloads are JSON in its RFC 8785 form (JCS): members in order, no spaces, one spelling for each number. A payload with a
number of magnitude 2^53 or more is refused, on both sides.

| Domain | Payload |
|---|---|
| `facts/document` | the served `document` |
| `facts/field` | `{"f": field, "n": node, "t": issued_at_ms, "v": value}` |

The scope is *origin*: the served JSON states its fleet, as `fleet`, 64 lowercase hex digits.

### What a commitment payload holds

The record as JSON, without spaces, its members in the order below and no `signature` member. Times and log positions are whole
numbers. The key is the participant's, the declarer's or the assessor's own, which the reader is configured with.
`announcement_sha256` is the lowercase hex SHA-256 of the announcement's payload: every other record answers one announcement.

| Domain | Members, in order |
|---|---|
| `commitment/announcement` | `requirement`, `declarer`, `terms`, `criteria`, `deadline_ms`, `announced_at_ms` |
| `commitment/offer` | `requirement`, `announcement_sha256`, `participant`, `bid`, `offered_at_ms` |
| `commitment/close` | `requirement`, `declarer`, `deadline_ms`, `announcement_sha256`, `closed_at_ms`, `offers` (a list of `hlc`, `sha256`) |
| `commitment/award` | `requirement`, `announcement_sha256`, `participant`, `declarer`, `offer_hlc`, `awarded_at_ms`, `operation_id`, `close_sha256` |
| `commitment/report` | `requirement`, `announcement_sha256`, `participant`, `outcome` (`"Fulfilled"`, `"Unknown"` or `{"Failed": why}`), `operation_id`, `reported_at_ms` |
| `commitment/assessment` | `requirement`, `announcement_sha256`, `assessor`, `satisfied`, `note`, `assessed_at_ms` |

## Checking AgentFacts from outside the fleet

To check that a record is whole, a reader needs no key, certificate or setting of the fleet: what it fetched holds everything.
To know **whose** it is, it needs the node's public key from the fleet's operator ([below](#what-a-good-signature-says)).

| | `/.well-known/agent-facts.json` | each field of `/.well-known/agent-facts/domain.json` |
|---|---|---|
| domain | `domain`, which must be `facts/document` | the board's `domain`, which must be `facts/field` |
| fleet id | `fleet` | the field's `fleet` |
| public key | `public_key_b64`, 32 bytes | the `public_key_b64` of the `nodes` entry that lists the field |
| carried signature | `signature_b64` | the field's `signature` |
| payload | `document`, in RFC 8785 form | `{"f": field, "n": node, "t": issued_at_ms, "v": value}`, in RFC 8785 form |

1. Refuse a record without `fleet`: its node does not run 3.x and must be upgraded. For a field, refuse one whose
   `node` is not that of its `nodes` entry.
2. **To know whose record it is**, take the key the operator gave you **for the node it names**, and refuse the record unless
   `public_key_b64` is that key. A document names its node in `id`, `did:mycelium:{node}`; a board in the entry's `node`. Refuse a node you
   hold no key for. Do not accept any key of the fleet: one node could then sign for another.
3. Refuse a payload with a number of magnitude 2^53 or more, before a parser can round it. Write the payload in its RFC 8785
   form.
4. Decode the carried signature: 73 bytes, `01`, then the key hint, then the 64-byte Ed25519 signature. The key id is
   `SHA-256("mycelium/key/v3" 00 ‖ 01 ‖ public key)`, and the hint must be its first 8 bytes.
5. Lay out [the signed bytes](#the-signed-bytes): suite `1`, the domain, scope kind `2`, the fleet id, the key id, the payload.
6. Verify the Ed25519 signature over them, with [the checks a library may leave out](#what-ed25519-checks).
7. For a document whose `certification` names a `publicKey`, that must be `public_key_b64`.
8. Judge its age by your own clock. A document is good for `ttl` seconds from its `issuedAt`, in milliseconds. A field has
   `issued_at_ms` and no end: set a bound of your own. An older record, still genuine, can be served to you again.
9. Act on the payload you verified, not on the JSON as it was served: `2` and `2.0` have one RFC 8785 form.

```python
def signed_bytes(domain: str, fleet: str, public_key: bytes, payload: bytes) -> bytes:
    key_id = hashlib.sha256(b"mycelium/key/v3\0\x01" + public_key).digest()
    name = domain.encode()
    return (b"mycelium/sig/v3\0" + bytes([1, len(name)]) + name + b"\x02" + bytes.fromhex(fleet)
            + key_id + len(payload).to_bytes(8, "little") + payload)
```

### What a good signature says

The holder of that key signed this record, and nothing in it has changed since. No more:

**Only the key tells who signed.** Anybody can make a key and sign a document or a field that names your node and states your
fleet's id, and every check above passes. `public_key_b64`, `fleet` and, on a board, which node a key belongs to are what the
sender says. That is why step 2 needs a key you had before you fetched; the fleet id is a filter, not a proof. A record that carries the CA's certificate for its key
is not built.

- **A stolen key** signs what verifies here, whatever the fleet has revoked, until the reader stops trusting that key: the operator
  has to tell you.
- **A document's `id` is not checked against its key**, and neither is a board's `node`.
- A field signed before its node changed keys does not verify with the board's one key until the node publishes it again.

[`tests/fixtures/agentfacts/vector.json`](../../tests/fixtures/agentfacts/vector.json) has a document, a board, their
payloads, changed ones with the name each is refused under, and a document and a board by another key that state this node and
fleet. The Python and TypeScript SDKs have no public function for
this; their tests (`mycelium-py/tests/test_sig_v3.py`, `mycelium-ts/tests/sig_v3.test.ts`) check that file by the steps above
and can be copied. In Rust, use `mycelium-agentfacts`: `SignedFacts::from_served` and `SignedField::from_served`.

## Names set aside

Set aside for records that do not exist in this form, and signable by nothing: `kv/entry`, `mesh/message`,
`mesh/bulk-ticket`, `swim/datagram`, `group/join`, `grant/request`, `catalogue/withdrawal`, `operator/setting`,
`audit/anchor`.

## What a caller envelope signs

A gateway's statement of whose call it carries. `text` is a `u32` length and UTF-8 bytes; integers are little-endian.

`call/envelope`: `text` principal ‖ `text` gateway node ‖ `u32` count of scopes ‖ each scope as `text` ‖ `u64` issue time in
ms ‖ SHA-256 of the application payload (32) ‖ `u64` id ‖ `text` target node ‖ `u64` the name of its process, 0
for none ‖ `text` kind of call ‖ one byte, `1` where the
call names the resource it acts on and `0` where it does not ‖ `text` that resource, empty where there is none ‖ SHA-256 of
what travels beside the statement (32).

What travels beside it is the mandate (`m`), the gateway's `call:` mandate (`cm`), the client's signature (`cs`), its nonce
(`cn`) and an OIDC user's exchanged token (`ot`), in that order: for each, one byte, `1` where the envelope has it and `0`
where it has not or holds `null`, ‖ `text`, empty where there is none. The text of the token is the token; of the others, their
canonical JSON ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)). So the digest binds that each is there, and what it says as RFC
8785 writes it: two numbers beyond 2^53 that round alike, or a name given twice with the same last value, read the same. The
records inside are signed themselves.

The verifier takes the keys it trusts for the gateway node, which must be the frame's sender, its own fleet, and **the kind the
call came under**: the envelope does not carry a kind, so a call moved to another one does not verify. It refuses a
target that is not itself, an issue time outside its window, and an id it has seen from that gateway at that time. A
mandate, the client's own signature and an exchanged token prove themselves; what this adds is that they were there, or were not.

## What a node signs of its process's name

`identity/process`: `text` the node ‖ `u64` the name ‖ `u64` when the process started (ms), with `text` and integers as above. The record
`sys/process/{node}` holds the name in 16 hexadecimal digits, the start in decimal and the signature in base64, a space between each two. One that does not
verify under a key the reader trusts for the node its key names is read as absent, and counted (`GET /stats` `process_names.records_refused`).

## What a node that is full signs

`call/busy`: `text` the node ‖ `u64` its process ‖ `text` the caller ‖ `u64` the caller's process ‖ `u32` how many calls ‖ for each the `u64` nonce of its frame,
which is its correlation nonce. The signal `sys.call-busy.v1` carries the number, the nonces and the signature in base64. One that does not verify is ignored, and counted
(`GET /stats` `busy_calls.refused`).

## What a node's own call and grant records sign

`text` and integers are as above.

| Domain | Payload, in order |
|---|---|
| `call/window` | `text` the gateway, as `node:{id}` · `text` the term · `u64` the end of the window (ms) |
| `grant/use` | one byte, `1` for a use and `2` for a release · `text` the grant, `{holder}/{term}` as the record's key names it · `text` the door, `gateway` or `provider` · `text` the door's node · `text` the use · `u64` made at (ms) · `u64` the end of the grant's window (ms) |
| `grant/refusal` | `text` the request, `{holder}/{request}` as the record's key names it · `text` the node that answered · `text` the principal that refused · `text` the reason · `u64` made at (ms) |

The reader compares the gateway and the term, the grant and the door, or the request, with the record's key, and allows the keys it trusts
for the node the record names. A window that fails is absent. A use record that fails reads as a use.

## What a mandate signs

`text` and integers are as above. The fleet is the one that is to accept the record, also when its authority is outside it.

| Domain | Payload, in order |
|---|---|
| `mandate/grant` | `text` `mycelium.mandate/grant/1` · `text` holder · `text` the authority that established it · `text` purpose · `text` scope · `u32` count of operations, and each as `text` · `u64` epoch · `text` term · `u64` valid from (ms) · `u64` valid until (ms) |
| `mandate/checkpoint` | `text` `mycelium.mandate/revocation-checkpoint/1` · `text` authority · `text` scope · `u64` sequence · `u64` issued at (ms) · `u32` count of revoked terms, and each as `text`, in ascending order of their bytes |
| `mandate/possession` | the SHA-256 of the first payload (32) · `u32` length and bytes of the request the grant is presented for |

In JSON the signature stands beside what it signs: `{"mandate": {…}, "signature": "<base64>"}` for a grant and
`{"checkpoint": {…}, "signature": "<base64>"}` for a checkpoint, with the names of the Rust types' fields inside. What a caller presents is
`{"grant": {…}, "possession": "<base64>"}`.

The holder makes the proof with its own key: a client with its certificate's, a node with its identity's. The request is the
operation, the resource before `@` and the digest of the arguments (`possession_request`), so a proof serves one call; in an
advertisement of a protected capability it is that advertisement.

## What a client and a supervisor sign

`text` and integers are as above. Both sign on their own device, for the fleet whose id `mycelium tls issue` wrote beside
their certificate, in `client-{issuer}-{name}.json` or `consent-{issuer}-{name}.json`. The id travels beside the signature as `f`,
64 lowercase hex digits. It is a hint for the refusal: a node that reads another fleet's there says so
(`client_signature_wrong_fleet`, `decision_wrong_fleet`), and it verifies under its own fleet's id whatever `f` holds.
**A client never asks a gateway for the id**: a gateway that chose the fleet could have the client sign for another one.

| Domain | Payload, in order |
|---|---|
| `call/client` | `text` principal · `text` operation · `text` the resource without a provider · SHA-256 of the arguments' canonical JSON (32) · `u64` issued at (ms) · `u64` the client process's instance · `u64` its counter |
| `grant/decision-service`, `grant/decision-consent` | `text` decider · `text` the node it is addressed to · `text` the grant's holder · `text` request · `text` decision, `issue`, `refuse` or `revoke` · `text` the grant's life in seconds, in decimal, empty where there is none · `text` reason, empty where there is none · `u64` issued at (ms) · one byte, `1` where a grade is named and `0` where not · `text` the grade, empty where there is none · one byte, `1` where the decision names what the decider saw and `0` where not; for `1`, `text` tool · `text` resource · `text` arguments digest · `u64` the request's expiry (ms) |

**The decider's principal picks the domain**, and with it the kind of key: `consent:` is a person's P-256 key and
`grant/decision-consent`, every other principal a service's Ed25519 key and `grant/decision-service`. The length of the key that a
decision carries picks nothing, so a decision signed by the other kind of key verifies nowhere, in
`SignedDecision::verify_signature` as little as at the gateway.

## What a knowledge record signs

`text` and integers are as above; `digest` is 32 bytes.

| Domain | Payload, in order |
|---|---|
| `knowledge/member-record`, `knowledge/external-record` | `text` the kind's tag · `text` issuer · `u64` made at (ms) · `text` subject · `u32` length of the body, and the body · `u32` count of links, and each as `u8` kind, `text` the target's issuer, `digest` the target's |
| `knowledge/member-head`, `knowledge/external-head` | `text` `mycelium.knowledge/head/1` · `text` issuer · `text` stream · `u64` sequence · `u8` `0` for a stream's first head, or `1` and the `digest` of the head before it · `text` the record's issuer · `digest` the record's |
| `knowledge/cohort` | `text` `mycelium.knowledge/cohort/1` · `text` operator · `text` cohort · `u64` sequence · `u64` valid from (ms) · `u64` valid until (ms) · `u32` count of members, and each as `text`, in ascending order of their bytes, each once |
| `rights/head` | holder, with a `u64` length · `u64` sequence · `u64` count of resources, and each as its name, with a `u64` length, and `u64` units |

The tags of the four kinds are `mycelium.knowledge/claim/1`, `mycelium.knowledge/observation/1`,
`mycelium.knowledge/assessment/1` and `mycelium.knowledge/acceptance/1`. A link's kind is `1` supports, `2` challenges, `3` derived
from, `4` supersedes, `5` retracts, `6` adopts. The digest of a record, or of a head, is the SHA-256 of its payload.

**Which of the two domains** a record or a head is in follows from its issuer's name, never from anything beside it:

- `node:{host}:{port}` is a member. Its records and heads are `member-…`, in its fleet. A reader uses its own fleet's id, so they
  count in no other fleet.
- Any other name is an outside issuer. Its records and heads are `external-…`, with no fleet, so it signs once for every reader.

A cohort declaration and a rights head are for one fleet, whoever signs them: an operator of two fleets signs for each.

**To check one without Mycelium**, you need the key, which the issuer or the fleet's operator gives you and never the record. For a
member's record you need the fleet's id too (`mycelium tls show` over the fleet's CA certificate). Then:

1. Lay out the payload from the record's fields, and compare its SHA-256 with the digest in the record's `id`.
2. Build the signed bytes with the domain the issuer's name gives, and [verify](#what-ed25519-checks).

The vectors `knowledge__*.json` and `rights__head.json` hold real payloads, with the record of each beside it.

In JSON the signature stands beside what it signs, as one base64 string: `{"record": {…}, "signature": "…"}`, and `head` or
`declaration` in the place of `record`. A published rights head is binary: the payload, then the 73 bytes with a `u64` length, or
the length zero for a head nobody signed.

## An application's own data

[`GossipAgent::sign_app`](../../src/agent/mod.rs) signs an application's bytes with the node's identity key as
`app/{name}` in the node's fleet (`GossipAgent::fleet_id`), and [`sig::verify_app`](../../mycelium-core/src/sig.rs) checks them. The name is 1 to 64 of `a-z`, `0-9`,
`.` and `-`, and the prefix is always added, so an application cannot make a record of the substrate.

**One exception:** `GossipAgent::sign_origin` signs in the two `facts/` domains, as this node in its own fleet, and it signs the payload
it is given. An application that calls it can make a document or a field of any content, a document naming another node included.

No function of a node signs bytes as they are handed over. A software consent key signs grant decisions and nothing else.

## What is signed outside the envelope

| Record | Signed message | Why |
|---|---|---|
| A KV write in gossip (`SignedData`) | `mycelium.kv/update/1` · `u32` length · the write without its remaining hops | the wire's form |
| A node's identity proof | `mycelium.identity/proof/1` · `u32` length · its 32-byte keys, one after another | read with the KV's identity records |
| A DPoP proof | a JWT of type `dpop+jwt` | RFC 9449; an identity provider reads it |
| A member's role claim | the claim's bytes, with no tag | not moved into the envelope yet |
| A CA's commitment to its successor | `mycelium/ca-commit/v1` · a zero byte · the 32-byte id of the predecessor · the SHA-256 of the successor's certificate | not moved into the envelope yet |
| Certificates, TLS handshakes, an identity provider's tokens | X.509, TLS, JWT | other standards |

[`unenveloped.rs`](../../mycelium-core/src/unenveloped.rs) makes the first three, one function for each, from the record's fields: it puts the tag
there itself and takes no message. They are public and hidden from the documentation, as `tls::sign_bytes` and `tls::verify_bytes` under
them are, because `mycelium` and `mycelium-core` are two crates. They are not for an application.

## Checking an implementation

[`tests/fixtures/sig-v3/`](../../tests/fixtures/sig-v3/generate.py) holds one file for each domain: the keys, the payload,
the exact signed bytes, the signature, and changed signatures with the name each is refused under. OpenSSL made the
signatures, from a script that uses no Mycelium code. The payloads of the `call/`, `grant/` and `mandate/` domains are of the record's own layout, with what
they state beside them; the other files' payloads are any bytes. The Rust, Python and TypeScript tests read the same files.

`scripts/check-signature-sites.py` fails CI on a signature or a verification made outside `sig.rs` that the baseline does
not list, in Rust, Python, TypeScript and shell, examples and templates included; on a listed one that is gone; and on a
line added to the baseline, or raised, without a reason on it. What it does not see is at the top of the script.
