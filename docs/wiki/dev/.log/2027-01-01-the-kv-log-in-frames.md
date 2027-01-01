## [2027-01-01] ingest | the KV's log and snapshot in the journals' frames

- The layout is in `mycelium-core/src/frames.rs`, one marker for each kind of file. The journals' bytes are unchanged.
- **A group in the log is everything since the last sync, not a batch.** Under `Async` a power loss can leave the second of two batches and not the first; by the
  journals' rule that would be damage, and every node of a room would refuse its files after one power loss.
- A file of another release is told from damage by this: no good frame of ours stands anywhere in it. It is checked before either file is applied, so `quarantine` cannot reach it.
- The first frame names the form of the entries: another form needs another name there, not another frame.
- What a snapshot lost shows by the count in its first frame: it is renamed into place whole, so nothing of it is ever torn.
- Pages: [runtime-invariants](../architecture/runtime-invariants.md), [deployment](../../../operations/deployment.md).
