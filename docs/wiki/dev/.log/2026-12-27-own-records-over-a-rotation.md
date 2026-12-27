## [2026-12-27] ingest | a node's own records stay its own over a rotation

- A rotation retires the old key, and what counts now (a mandate, a call, a marker of another door) is refused under it. A node reading
  back what **it** wrote is another question: `gateway_caller::{own_retired_keys, made_by_node}` let its retired keys count there, for a
  record made up to the retirement, and `call_issuer::RecordKeys` does the same for grants and checkpoints. A stolen key never counts.
- The time is the record's own word, so a thief with a retired key can date one back. Only this node's own bookkeeping reads it so; who has
  reason to think of a thief calls the key stolen.
- A window record says when it ends, not when it was made: it counts when a window of the longest kind could have begun by then.
