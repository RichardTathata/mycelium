## [2026-12-13] ingest | #974's sixth review: a refused open allocates nothing; the registry names the holder

- **A refused open did real work, unthrottled.** `register_tool_as` registered the `mcp.invoke` receiver before the
  vacancy check (each registration clones the kind's sender list, never pruned until a delivery, and evicts client
  serve streams), and the fifth review refunded every refused open. Now a vacant-only registration checks
  `Registrations::holder_other_than` (and the frame size) first, so a refusal allocates nothing; and only a
  `tool_name_settling` refusal is refunded. Rule worth keeping: **decide refusals before allocating anything a refusal
  leaves behind, and refund only what passes with time.**
- **The registry reports who refused.** `Registrations::register_vacant_or_holder` /
  `HeldKey::register_written_vacant_or_holder` return the holding registration under the lock that refused;
  `tool_name_settling` iff it is the replaced closed stream's registration — no second `holds()` read.
- **The dispatch record is taken by the handler** (`take_self_dispatch`), so a second delivery finds none in every
  build; the guard removes it only if it is still its own (a token), and the envelope id comes from the framing
  (`frame_envelope_with_id`), not a re-parse.
- **Name changes, not bucket changes:** one store predicate watcher on `tools/` bumps a per-name generation
  (`NameChanges`), so a write wakes only the streams of its name.
- **SDKs:** Python validates a `call` event's fields' types (`null` is `ToolProtocolError`, not `"None"`).
