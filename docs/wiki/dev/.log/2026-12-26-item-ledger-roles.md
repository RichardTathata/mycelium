## [2026-12-26] ingest | the role machine, and its tie to the model

- `src/item_ledger/role/`, used by no companion. Page: [item-ledger-roles](../companions/item-ledger-roles.md), new. The design's
  model moved into `mycelium-model` (`store`), with `feed` for the order of a list and a pass's end, and `world` for the tie.
- **Run the code against the model from the first day.** The first 300 runs found a wrong step in the machine and three
  places where the model was too strict; run 230,000 found a protocol fault that both reviews and the model had missed.
- **A property that is switched off for a setting is a hole.** The model did not check "lacks nothing" where late values were
  allowed, which is where it broke.
- **A test that lets things run out proves nothing about them:** all leases had expired before the world came to rest.
- **A plan that is put off each time it is looked at is never carried out:** a mirror whose list was given up at every look
  never made its pass.

Added the same day, from the review of #1182: a mirror that has not taken in the primary it followed fills before it serves,
because an item completed while it was away would be offered again. The machine served at once before; the test failed first.
