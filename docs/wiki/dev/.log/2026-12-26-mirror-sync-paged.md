## [2026-12-26] ingest | a mirror of a large store finishes its first sync (#1180)

One RPC answer over the 10 MiB frame is dropped by the writer; the asker sees a timeout and asks again. The tuple space's
replay chunk (200 records or 32 MiB) and the blackboard's snapshot (the whole board) both could pass it, so a mirror's
first sync never finished and a promotion served only what came after the join. Seen failing on `main` and on 2.46.0.

- The serving side bounds the answer, from `mycelium::MAX_FRAME_BYTES`; the size is checked before a record is added, and a
  chunk or page always holds one whole record.
- The board's acked-id trailer moved to the last page: sent on the first, an ack between two pages whose replicated record
  was lost brought the fact back.
- An item no frame can carry is refused where there is a mirror, and passed over with a warning where it is already stored.
- Found by repeating the tests: a write after the sync was answered, and before the mirror's advertisement reached the
  primary, was in neither the answer nor the replication (1 join in 30, the primary already known); the tuple space never
  repaired it. A node that asks to sync is a mirror from that moment (`note_joining`, before the store is read).
- The review of #1183 found two more: a promoted mirror still took the old primary's records (`MirrorGate`), and a sync of more
  than 10 000 chunks never ended. Names past a 16-bit length field corrupted a log and are refused; the gateway's 2 MB default
  answered before the space could.
- Lesson: an answer that grows with a store needs a bound where it is built. Left: the board's `read` over RPC is still
  one answer.

Pages: `docs/operations/companions.md`, `docs/features/{tuple-space,blackboard}.md`,
`docs/wiki/dev/companions/{tuple-space,blackboard}.md`, `docs/plans/mycelium-tuple-space.md`.
