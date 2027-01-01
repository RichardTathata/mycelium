## [2026-12-27] ingest | a gateway's journal of the calls it issued

- `src/agent/call_journal.rs`: `calls/issued.journal`, one synced entry before a call is sent (term, provider, window, a salted digest of
  the door's handle) and one before a cancel is acknowledged. The two KV records follow unsynced, and a restart writes them again.
- Why a digest: the doors ask only whether this is that call.
- Why it refuses no start, unlike the grant journals: forgetting a use runs a call twice, forgetting a call lets it run to its
  window's end.
- A door's table wins over what the journal gave back, and an id used again names the new call.
- Pages: [owner-signed records](../owner-signed-records.md), [mandates](../../../features/mandates.md).
