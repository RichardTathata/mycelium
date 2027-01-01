## [2027-01-01] ingest | a write with `min_acks` is answered at the Nth peer

- `replica_sync::ask` has one question open for each peer and reads the answers as they come; a round that waited for all of them gave a dead
  peer's five seconds to every write.
- "Too few" has to hold for a second: a node that has just started has an empty peer list, and the list is no census.
- A peer without `[persistence]` is asked once: its log is set before it serves the question, or never.
