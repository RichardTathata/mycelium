## [2027-01-01] ingest | a grant request is signed by the node that asked

- `grant/{holder}/{request}` was signed by nobody. It is `grant/request` now (`src/agent/grant_requests.rs`), and every reader goes through
  `at` or `open`.
- **The id names its maker.** A signature alone let a member put a request of its own under another's id beside it, which stops a person's tool from
  choosing. With the node in the id, and the id checked against the signer, one id has one maker.
- **Who may ask for a client is the rule of a call**, one function beside it (`gateway_caller::may_speak_for`).
- **The writer keeps its record while it needs it.** The waiting agent writes its request again over another member's write, at the pace of a revocation.
- **Left:** a client's request is not written again by its gateway; `consumed` is still unsigned (I4a).
- Pages: `docs/features/grants.md`, `docs/reference/signatures.md`, `docs/wiki/dev/owner-signed-records.md`.
