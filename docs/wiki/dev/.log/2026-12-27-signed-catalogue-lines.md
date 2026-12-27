## [2026-12-27] ingest | catalogue lines signed by a key pair, with an expiry; acceptances name their fleets

- `catalogue/entry` and `catalogue/acceptance` are the first records of the substrate signed by a pair outside certificates. The pattern for
  the next ones: the configuration names a key by id, the record carries the key, the reader hashes before it reads.
- **A distinct type found the call sites**: `sig::KeyId` in place of `[u8; 32]` made every door that took a raw Ed25519 key fail to
  compile, the fuel policy and the invocation log among them.
- **An expiry has two sides.** A round that refused expired lines and still let one hold its name would have left the capability with
  no provider: the contest reads the same clock as the passes.
- Republishing unchanged content must not sign again: a new expiry is a new line, and would drop the review each time a CI job ran.
- Issues closed with it: #1128 (`publish` refused no shadow-lane name; the substrate's names were the same hole), #1130 (three key parsers, one of
  which sliced inside a character; there is one now, `capability_config::key_id_from_str`).
- **The review's lesson:** a cache of verdicts with a bound and one pool for good and bad is a cliff an attacker chooses. The provisioner now
  keeps the verdicts of exactly the lines that are in the catalogue. And work that waits for a peer does not belong inside a round:
  staging ran there, and one silent holder a line cost five seconds each.
- Left: nothing compares two sequences, so a withdrawn line can be offered again until it expires.
- Pages: [security](../security.md), [owner-signed-records](../owner-signed-records.md).
