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

Added 2026-12-27, from the second review:

- **A property that excuses a state hides it.** Each "at rest" property excused every state with a damaged store. So the model
  could not say that nobody would ever serve beside one, though a whole store stood next to it. Now it excuses only those
  without a whole store that holds something. The old rule breaks three properties after 21 steps.
- **A harness that is kinder than the driver hides the class of fault it was built for.** The world applied a write at once and
  told the machine later; a driver does both together, later. The whole rule for writes that land late could be taken out.
- **A clocked simulator that does not know the model found what the model lets pass:** how long nobody serves, how long an item is
  hidden, how often a lease is granted twice.

Added 2026-12-27, from the third review:

- **A whole log is not a present one.** A node that came back with its log served at once, and offered again what had been finished
  since the log's last record. A rolling restart does that. Now it makes one pass first over the mirrors that it sees.
- **A mirror that is told begins at once; one that reads an advertisement begins a look later.** Without the message, the pass
  before opening would have cost two or three looks on each restart.
- **"Nothing was lost" is not for the survivor to say.** It knew the other to the last that it had *heard*. A damaged node that may
  have served is always named, and only one that had given all it had to this life is not.
- **What the model lets happen at any moment, the tie accepts at any moment.** Time is not in the model, so its limit could always run
  out, and a machine that opened too soon passed as one whose wait was over. The tie now allows it only where the machine said so.
- **Sort what is left by why, and do not call it noise.** Of the runs that still offered finished work, a sample of six looked harmless.
  Sorting all of them by "had it heard of the other?" found one that had, and behind it a rest between passes that could outlast the
  fill limit. The same for losses that nobody named: two of fifteen were a damaged node that was whole again before the next look.

Added 2026-12-27, from the fourth review:

- **What lets anything happen at any time cannot say that something never does.** The model's limit may come at any moment, so a
  machine whose limit never came looked right. Each rule about time needs a test of its own.
- **Seeds from 0 are one sample, taken again and again.** 80,000 runs passed in each CI run, and a node that opened beside a mirror it
  had just heard of was found at seed 9,003,470. CI takes a fresh range now, and prints it.
- **Progress is what the one that waits needs, not that somebody is busy.** A slow mirror that took page after page kept a whole
  primary shut for 451 looks.
- **"It was empty" is old news.** A store with a history need not wait for a mirror that says so. An empty store has to: opened beside
  it, it would hide what the mirror was given since. The tie found that in the first version of the rule.
- **A tie that never failed on a planted fault proves nothing about it.** "Ended" was at first taken from any time in the mirror's life.
  That let pass a node which opened after the mirror had taken "ended" back. Asked for harm, the plant shows about once in 70,000
  runs of a kind, so its seeds are in the fixed test.

Added 2026-12-27, from the confirmation of the fourth review:

- **A write that is asked for is not one that is made.** Where every log refused, an empty primary counted each page it was offered as
  progress, and filled for ever.
- **A seed is a fixed test only as long as nothing draws one number more.** Two of five still showed their fault after one more draw.
  Each now asserts that its run gets to the state it is there for.
