## [2026-12-26] ingest | a fleet's id, the 3.0 CA marker and key files, and no key without a certificate

- `deprecations.md` §268; page: [security](../security.md), the new section on the fleet, its marker and its keys.
- **`caGeneration` alone could not tell a 3.0 CA from a 2.x one**: a first CA carries no extension. The marker
  (`1.3.6.1.4.1.67762.2.2`) does, and holds the fleet's id and the CA's ML-DSA-65 key.
- **The fleet id of the pinned fixture was computed a second time with OpenSSL alone** from the two seeds: the same 64 digits.
- **Closing the legacy class under a first CA broke first contact.** Peers had learned each other's key from the TLS handshake; the
  certificate record came with the first state sync, up to a health interval later. A node now hands its record over on each
  connection. Fourteen of 2,400 library tests failed; ten of them were this one cause.
- **rcgen writes a 2 KB extension**; the CA certificate is 2.3 KB and is never sent in a handshake.
- **A refusal at the handshake is named by the dialling side**: in TLS 1.3 the client checks the server first, so the listener never
  sees the other fleet's certificate.
