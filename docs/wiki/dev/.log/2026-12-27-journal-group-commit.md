## [2026-12-27] ingest | the node-local journals sync together what waits together

- `gather` takes the appends already queued behind one, `Writer::append_all` writes them at once, syncs once and answers each. Bounded at
  256 records or 1 MiB, because every record of a group waits for its sync and falls with it. No waiting for a group to fill.
- An acknowledgement is unchanged. A failed sync now fails up to a group, and poisons as before.
- The group's size is not recorded for a replay. The KV log's is, because it decides the bytes of a recorded file effect; this journal's
  disk is outside the recorder.
- After its sync a group checks that the file of the journal's name is still its own (device and inode). Without it a moved
  `uses.journal` took every later use with it, and only a compaction ever noticed: the use memory and the evidence have none.
- A new start takes the file's number from the file it opens, since some file systems give another one at a rename.
- Groups and checksums together would have kept a node from starting after a power loss: a hole in the middle of a group nobody was
  answered on read as damage. Each frame says its place in its group, and a hole is cut where no later group follows. Checksums have no
  key, so without the marker a record could have posed as that later group.
- What a start cuts is in the audit (`journal/cut/{journal}`), since a disk that loses the last group later looks the same.
- Pages: [runtime invariants](../architecture/runtime-invariants.md).
