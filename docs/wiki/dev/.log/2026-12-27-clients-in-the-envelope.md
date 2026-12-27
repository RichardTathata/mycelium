## [2026-12-27] ingest | clients, holders and deciders sign for one fleet

- `call/client`, `mandate/possession`, `grant/decision-service`, `grant/decision-consent`. The fleet's id comes from the issuer's
  public file (`tls::{client_file, read_client_file}`), for a person's certificate too; no signer asks a gateway for it.
- The decider's principal picks the domain (`grant_decision::domain_of`). The public `verify_signature` had gone by the key's
  length: a check that an auditor runs must be as strict as the door's.
- `f` beside a signature is an unsigned hint, for a refusal that says *another fleet*. Nothing is verified under it.
- A member holder proves possession through `verify_record_by`, a client through `verify_client`, which is now for possession only
  by its signature: domain and fleet are inside it.
- Pages: [security](../security.md), [owner-signed records](../owner-signed-records.md).
