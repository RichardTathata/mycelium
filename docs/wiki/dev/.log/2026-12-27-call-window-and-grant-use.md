## [2026-12-27] ingest | a call's window and a grant's use are signed in the envelope

- `call/window` and `grant/use` are signed through `gateway_caller::sign_as` and checked by `signed_by_node`: the keys that count
  for the node the record names, this node's fleet, and the domain. Both are records a node reads back as its own.
- The old signatures stated no fleet, so a node's record from one fleet counted in another where the node had the same name and
  key: a directory copied or moved. Shown by `a_window_and_a_use_record_of_another_fleet_are_not_this_nodes`.
- A use record carried its signer's key, and the reader compared it with the trusted ones; the envelope's key hint replaces it.
- The grant-use journal (`grants/uses.journal`) is not signed and did not change here.
- Pages: [security](../security.md), [owner-signed records](../owner-signed-records.md).
