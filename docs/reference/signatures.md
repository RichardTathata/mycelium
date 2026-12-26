# Signatures: the envelope and the registry of domains

A signature in Mycelium's signing envelope says what it is about, whose fleet it belongs to and which key made it, all
inside the signed bytes. A signature made for one kind of record, one fleet or one key is refused as any other. This page
is the format. The code is [`mycelium-core/src/sig.rs`](../../mycelium-core/src/sig.rs); where the two differ, the code
is right.

> **Not built yet.** No record of the substrate is signed in this form. Each kind moves to it in a change of its own, and
> until then is signed as before. What an application can use today is [`sign_app`](#an-applications-own-data). The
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

**The fleet id** is `SHA-256("mycelium/fleet/v3" 0x00 ‖ Ed25519 key ‖ ML-DSA-65 key)` over the keys of the fleet's first CA. Every CA
certificate of the fleet carries it ([oid-arcs.md](oid-arcs.md#the-fleet-profile)), and a node reads it there.

## Suites

| Suite | Algorithms | Public key bytes | Signature bytes |
|---|---|---|---|
| `1` | Ed25519 | 32, raw | 64 |
| `2` | ECDSA over P-256 with SHA-256 | 65, the uncompressed X9.63 point | 8 to 72, DER |
| `3` | Ed25519 **and** ML-DSA-65 | 1984: Ed25519 (32), then ML-DSA-65 (1952) | 3373: Ed25519 (64), then ML-DSA-65 (3309) |

- **Ed25519 is verified strictly**, alone and in a pair: `S` below the group's order, a canonical `R`, neither `R` nor the
  key of small order. A key that is of small order, or not canonically encoded, is refused when it is read.
- **A pair is two signatures over the same bytes**, and those bytes name suite `3`. One half is therefore not a valid
  suite `1` signature, although the Ed25519 key may be one a node also uses alone.
- **ML-DSA-65** is FIPS 204's pure mode with an empty context. It comes from aws-lc-rs, the library a `tls` build already
  uses for its key exchange. A build without `tls` has none of this module, and nothing here changes which algorithms TLS
  offers or accepts.

## What a record carries

`suite (1) ‖ key hint (8) ‖ signature bytes`: in JSON one base64 string, standard alphabet with padding; in a binary
encoding, bytes. The key hint is the first 8 bytes of the key id.

The hint is not signed, so it is held to one value. The verifier starts from the keys it allows for the author the record
names, tries each of those whose id begins with the hint, 16 at most, and refuses the record when none does, even if
another allowed key would verify it. Nothing looks a key up by its hint.

**Signature bytes are not an identity.** An ECDSA signature can be altered and still verify, and ML-DSA and ECDSA sign
differently each time. De-duplicate and check for replays on the payload.

## Refusals

The domain fixes one suite. The suite byte in a record chooses nothing; it can only be refused. Checks run in this order.
With the `metrics` feature each refusal is counted by domain and name, as
[`mycelium_signatures_refused_total`](../operations/metrics.md).

| Name | Meaning |
|---|---|
| `signature_encoding` | not canonical base64 |
| `suite_unknown` | the suite byte names no suite |
| `suite_unexpected` | a suite, but not the domain's |
| `pair_half_missing`, `pair_half_repeated` | one half of a pair alone, or twice |
| `signature_length` | another length the suite does not have |
| `no_key` | the verifier holds no key for the author |
| `key_kind` | it holds keys, none of the domain's suite |
| `key_hint` | no allowed key's id begins with the hint |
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
| `ca/succession` | pair | fleet |
| `identity/revocation` | pair | fleet |
| `membership/removal` | pair | fleet |
| `identity/role` | Ed25519 | fleet |
| `audit/record` | Ed25519 | fleet |
| `audit/checkpoint` | pair | fleet |
| `capability/policy` | pair | fleet |
| `consensus/message` | Ed25519 | fleet |
| `call/envelope` | Ed25519 | fleet |
| `call/exchanged-token` | Ed25519 | fleet |
| `call/client` | Ed25519 | fleet |
| `call/window` | Ed25519 | fleet |
| `grant/decision-service` | Ed25519 | fleet |
| `grant/decision-consent` | P-256 | fleet |
| `grant/use` | Ed25519 | fleet |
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
| `commitment/offer` | Ed25519 | fleet |
| `commitment/close` | Ed25519 | fleet |
| `commitment/award` | Ed25519 | fleet |
| `commitment/assessment` | Ed25519 | fleet |
| `catalogue/entry` | pair | none |
| `catalogue/acceptance` | pair | none |
| `app/{name}` | Ed25519 | fleet |

Set aside for records that do not exist in this form, and signable by nothing: `kv/entry`, `mesh/message`,
`mesh/bulk-ticket`, `swim/datagram`, `group/join`, `grant/request`, `catalogue/withdrawal`, `operator/setting`,
`audit/anchor`.

## An application's own data

[`GossipAgent::sign_app`](../../src/agent/mod.rs) signs an application's bytes with the node's identity key as
`app/{name}` in the node's fleet (`GossipAgent::fleet_id`), and [`sig::verify_app`](../../mycelium-core/src/sig.rs) checks them. The name is 1 to 64 of `a-z`, `0-9`,
`.` and `-`, and the prefix is always added, so an application cannot make a record of the substrate.

`GossipAgent::sign_with_identity` signs the bytes it is given, as they are. It refuses any that begin `mycelium/sig/`, so
it never makes a signature this format would accept. A software consent key refuses them too.

## Checking an implementation

[`tests/fixtures/sig-v3/`](../../tests/fixtures/sig-v3/generate.py) holds one file for each domain: the keys, the payload,
the exact signed bytes, the signature, and changed signatures with the name each is refused under. OpenSSL made the
signatures, from a script that uses no Mycelium code. The Rust, Python and TypeScript tests read the same files.

`scripts/check-signature-sites.py` fails CI on a signature or a verification made outside `sig.rs` that the baseline does
not list, in Rust, Python, TypeScript and shell, examples and templates included; and on a listed one that is gone.
