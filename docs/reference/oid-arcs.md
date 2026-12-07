# Object identifiers: the arcs under PEN 67762

Every object identifier Mycelium writes into a certificate sits under **1.3.6.1.4.1.67762**. That is the Private
Enterprise Number IANA registered for the project (registry: https://www.iana.org/assignments/enterprise-numbers/).
This page lists the sub-arcs allocated under it. An arc not listed here is not allocated.

| Arc | OID | What it is | Constant (code is canon) | Since |
|---|---|---|---|---|
| `67762.2` | `1.3.6.1.4.1.67762.2` | CA certificate extensions (identity-and-lifecycle I2) | — | v2.42.0 |
| `67762.2.1` | `1.3.6.1.4.1.67762.2.1` | `caGeneration`: a non-critical extension on a CA certificate, a DER `INTEGER`, the CA's generation (absent = 0) | [`CA_GENERATION_OID`](../../mycelium-core/src/tls.rs) | v2.42.0 |
| `67762.7` | `1.3.6.1.4.1.67762.7` | consent certificate extensions (identity-and-lifecycle I7) | — | v2.42.0 |
| `67762.7.1` | `1.3.6.1.4.1.67762.7.1` | the consent grade: a non-critical extension on a consent certificate, a DER `UTF8String` holding the grade's exact text | [`CONSENT_GRADE_OID`](../../mycelium-core/src/tls.rs) | v2.42.0 |

**Decided 2026-11-24:** the maintainer confirmed this layout — `1.3.6.1.4.1.67762.7.1` for the consent grade and
`1.3.6.1.4.1.67762.2.1` for CA generation, each keeping the sub-arc it had under the provisional documentation PEN.
The switch ships in v2.42.0 (`deprecations.md` §196); every release before it, v2.41.x included, wrote neither arc.

Each OID's arcs and DER encoding are pinned by a golden test:
`the_registered_ca_generation_oid_and_its_encoding_are_pinned` and `the_grade_extensions_oid_and_each_grades_der_are_pinned`
(`mycelium-core/src/tls.rs`).

## Who allocates the next

The maintainer allocates the next arc, in the pull request that first writes it. That pull request:
- adds the row to the table above;
- adds the constant beside its golden test in `mycelium-core/src/tls.rs`;
- names the arc in its description.

A new kind of extension takes the next unused sub-arc directly under 67762. A new extension of an existing kind takes
the next leaf under that kind's sub-arc. The numbers need not be consecutive: `2` and `7` were taken over from the
provisional layout below. Nothing is allocated ahead of use.

## An arc is never reused

An OID is permanent once any certificate carries it. A certificate cannot be recalled from every place it was copied,
so a reader must never meet an old certificate whose extension now means something else. If an extension is
withdrawn, its row stays here, marked *withdrawn* with the date, and its number is never given to anything else.
Changing an extension's encoding takes a new OID; the old one is not reinterpreted.

## Retired: the provisional documentation-PEN arcs

Until v2.42.0 the two extensions used provisional arcs under PEN **32473**. RFC 5612 reserves that PEN for
documentation, and it is not the project's to allocate. Only test builds wrote these arcs (`provisional-consent-grade`,
`provisional-ca-generation`, which need `--cfg mycelium_unstable_provisional_oids`); no shipped binary did. No build reads them now,
and none reads them as the registered extension:

| Retired OID | Was | Read now as | Constant |
|---|---|---|---|
| `1.3.6.1.4.1.32473.2.1` | `caGeneration` | a CA carrying it is refused by name (`CaGenerationError::Retired`). It is never read as generation 0 | [`RETIRED_CA_GENERATION_OID`](../../mycelium-core/src/tls.rs) |
| `1.3.6.1.4.1.32473.7.1` | the consent grade | no consent identity, alone or beside a registered grade (never reinterpreted). The door refuses it (`consent_grade_oid_provisional`); the door and the fold count it once its chain verifies to the fleet CA | [`RETIRED_CONSENT_GRADE_OID`](../../mycelium-core/src/tls.rs) |

Upgrade notes: [`deprecations.md`](../guide/deprecations.md) §196.
