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
- **What an honest node does after a theft was the review's finding, three times.** A thief's head blocked the stream for good at a reader that had
  taken it: a checkpoint now names its key and gives way. Withdrawn support counted again, since the withdrawal fell with its key: it now
  stays out at a reader that held the withdrawal before. A changed byte in the journal of a node's own heads read as a torn tail.
- **A checkpoint protects the reader from the issuer too.** The same replacement let an authority call its own key stolen and begin its stream again
  without its history. So the reader keeps what gave way, and tenure decides nothing from such a stream.
- **A better signature is not a better record.** Letting one under the present key take the place of one under a replaced key hid a warning once the
  present key was called stolen: the older one was what still carried it.
- **More careful is not less weight.** The first form let any withdrawal under a stolen key stand, and `Retracts` works on a challenge too: a thief
  could have taken warnings away. The rule holds for support alone, and only for what was held before the theft was known.
- **#1191:** after an append in doubt, a ledger that goes on hands the same units out twice. The doubt is set before the wait, so a
  caller that stops waiting leaves it too; a refusal's own record sets none.
