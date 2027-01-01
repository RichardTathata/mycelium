# Object identifiers in our certificates

Some certificates of a fleet carry data that is ours. Each piece has a number, an object identifier, under **1.3.6.1.4.1.67762**, which [IANA](https://www.iana.org/assignments/enterprise-numbers/) has registered for this
project. This is the whole list. A number that is not here means nothing.

| Number | What it is | In the code |
|---|---|---|
| `1.3.6.1.4.1.67762.2.1` | `caGeneration`, on the certificate of a CA: how many CAs this fleet had before it. An `INTEGER`; if it is missing, 0 | [`CA_GENERATION_OID`](../../mycelium-core/src/tls.rs) |
| `1.3.6.1.4.1.67762.2.2` | the fleet profile, on the certificate of a CA: see below | [`FLEET_PROFILE_OID`](../../mycelium-core/src/tls/fleet_profile.rs) |
| `1.3.6.1.4.1.67762.3.1` | `firstIssuedMs`, on every certificate that a fleet's CA issues: when it first certified this key for this name, in milliseconds since 1970. An `INTEGER` | [`FIRST_ISSUED_OID`](../../mycelium-core/src/tls.rs) |
| `1.3.6.1.4.1.67762.7.1` | the grade of a consent certificate. A `UTF8String` | [`CONSENT_GRADE_OID`](../../mycelium-core/src/tls.rs) |

`2` is for the certificates of a CA, `3` for all that a CA issues, and `7` for consent. None of these extensions is marked critical. Tests hold the numbers and their bytes, in `mycelium-core/src/tls.rs` and
`mycelium-core/src/tls/cert_golden_tests.rs`.

`firstIssuedMs` is never later than the certificate itself. A certificate that breaks this, or has the extension twice or in a longer form than needed, is read as if it had none, and then it counts for nothing.

## The fleet profile

```
SEQUENCE { version INTEGER (3), fleetId OCTET STRING (32), mlDsa65Key OCTET STRING (1952) }
```

For the first CA of a fleet, `fleetId` is `SHA-256("mycelium/fleet/v3" 0x00 || the CA's Ed25519 key || mlDsa65Key)`. If it is not, the certificate is refused. A later CA has new keys and the same `fleetId`, and the signed
word of the CA before it says that it may. There is one way to write the value. Anything added, repeated or longer than needed is refused, and so is a certificate that its own key has not signed.

## Two numbers that are refused

`1.3.6.1.4.1.32473.2.1` and `1.3.6.1.4.1.32473.7.1` stand for the generation and the grade in test builds that nobody has released. The number 32473 is reserved for documentation. A CA that carries the first is refused by
name. A certificate with the second gives nobody a consent identity.

## To add one

The maintainer gives out the next number, in the change that first writes it. That change adds a row here, the constant, and a test that holds its bytes.

**A number is never used again.** A certificate cannot be called back from everywhere it was copied to. So if an extension is given up, its row stays and says so, and a new form of an extension gets a new number.
