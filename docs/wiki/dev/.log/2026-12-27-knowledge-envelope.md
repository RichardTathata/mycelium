## [2026-12-27] ingest | knowledge records, cohorts and the rights ledger's head signed in the signing envelope

- Behaviour and upgrade: `deprecations.md` §289. Pages: [security](../security.md), [owner-signed-records](../owner-signed-records.md), the rows
  `rights/head` and `knowledge/head`; the format in `docs/reference/signatures.md`.
- **One place picks the domain**: `Issued::{sign, verify}` in `src/knowledge/issuer.rs`, from the issuer's name. A reader's fleet is an
  `Option`, since a node without `[tls]` still reads outside issuers' records.
- **Writing the page found the gap.** It had to say how an honest node recovers after a theft. It could not: `put_signed` answered
  with the attribution it held and dropped the new signature, so the record stayed out for good. `KnowledgeStore::decide` now
  replaces a signature that no longer counts by one that does, and nothing else.
- **There is no "sign everything again" call, on purpose**: a store holds what a thief wrote in the node's name beside what the node
  wrote, and cannot tell them apart.
- **A statement of the present needs the present key.** The member view takes retired keys for records that stand, and heads were read with
  the same view, so somebody who had left could move a stream on. `MemberKeys::retired` tells the two apart: `Authenticity::Retired`.
- **A node signs again what it holds, not what it finds** (`own_heads.rs`). Reading its heads back from the store would sign a thief's.
- **`not_linked` was left out**: a record names no stream, and nothing says that every record lies under a head, so a reader that held one
  head would drop honest records of another stream. It is the reader's own setting to make, for an issuer it knows.
- **#1191:** after an append in doubt, a ledger that goes on hands the same units out twice. The doubt is set before the wait, so a
  caller that stops waiting leaves it too; a refusal's own record sets none.
