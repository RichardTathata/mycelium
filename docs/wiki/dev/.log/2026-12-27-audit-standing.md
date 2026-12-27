## [2026-12-27] ingest | audit records judged by what links them

- **A signature has no time in it.** Every rule that read a record's own date to decide whether an ended key may have signed it was a rule the thief
  fills in. What does carry time: a link under a key that is good now, and a reader's own memory of having seen it.
- A yes without its basis is what misled: `verified` was true for a branch written after the theft. The basis goes wherever the record goes.
- Memory is kept only for what stands (`remember`): a certificate while a record needs it, a point while its key's end does not void it. Otherwise a member
  fills it.
- A node must not take its own store's word either: at a restart, and before pruning, it asks what it remembers of itself.
- "Not signed" and "cannot be checked here" are two answers. After a new CA they are the two a newcomer has to tell apart.
- Left: nobody outside the fleet can check any of it until nodes sign what they saw.
- Pages: [owner-signed-records](../owner-signed-records.md), `docs/operations/audit.md` §3, `docs/threat-model.md`.
- **A start is a signature over what it finds.** The first record after a restart links the head it recovered, so whatever recovery takes on, the node vouches for. It takes on only
  what its current key links or what it wrote down itself; order in the store is any member's to choose.
- **Two histories are not always a thief.** An empty node that seals before it has its log back makes one by itself. So it waits, bounded, and a conflict that can be explained ends
  in the open, with the explanation in the log for good.
- A journal without a checksum turns a changed length into a torn tail, and the repair then cuts away good records. The length has a checksum of its own.
- **A checksum has no key**, so a search for the next good frame can be fooled by a record that holds one. A marker that no record can put into the file answers that: a record that
  would is laid out in hex. Refusing it instead would let the owner of a certificate keep the revocation of its key out of the journal (`src/agent/journal.rs`, `frame`).
- Journals with binary records, where others choose some of the bytes: the identity's (`revocations`, `client-certs`) and the audit history. The rights ledger and the audit
  head are binary with none of others' choice; grants, evidence, epochs, effects and knowledge are JSON, which holds no `0xFF`.
