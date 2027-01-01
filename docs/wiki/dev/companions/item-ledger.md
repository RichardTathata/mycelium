# The item ledger — what two companions' stores share

↑ [companions](companions.md) · for [tuple-space](tuple-space.md) and [blackboard](blackboard.md)

Code: `src/item_ledger/`; its module doc is the statement of the rules. **The tuple space stands on it, the blackboard not yet.** It is the first
part of the change that makes two primaries of one namespace become one (#1176) and lets a primary that restarts empty
collect what its mirror holds (#1181).

## The idea

**One value for each id, in one order, and a merge that takes the larger.** `unknown < live@0 < done@0 < live@1 < done@1 …`.
A put, an advance, a completion, a replicated change, a page and a log record are the same operation (`Ledger::apply`), so
none of them needs an order, a phase or a memory of what was already sent.
**In any order, for values that are not refused:** whether a completion is refused can depend on what is held when it comes,
so an item that comes after its refused completion is live.

What this replaces in the companions: an item that gets a new id when it advances or moves; a bounded memory of acked ids,
which forgets; and *absent there, so completed*, which is false after a loss.

## Decisions, and why

- **A module of `mycelium`, not a crate.** Both companions reach only the public API, as with `src/election.rs`. A crate
  would have to be published before them and owe every row of the [checklist](onboarding-checklist.md) without being a
  companion. Here the clock and random gates see it, and public items are not dead code in a minimal build.
- **Done at a hop stands below live at the next.** After a split where one side finished an item and the other advanced it,
  the item goes on: an advance that a caller was told is accepted is not dropped. The other order needs no hop in a
  completion and loses that advance.
- **Runs are never joined across hops.** Recording a higher hop than the true one would bound the memory, and would drop an
  item that another store advanced. The gauge is `Ledger::done_runs`.
- **Two contents at one hop: one stands**, by fingerprint, the same at every node. The dropped one is reported.
- **Items are never refused, completions sometimes** (`Ledger::admit`): of a term dated far ahead, or of this store's own
  term past what it has issued, or of a new term when 65,536 are remembered (not a hard bound: an item that is held can always be
  finished, and its term is then remembered). A refused run still ends what the store holds live. `Pass` counts refusals, and a pass ends
  in spite of them; otherwise two stores that disagree would compare for ever.
- **A new term at every opening.** Two stores that open from logs of one earlier life then never issue one id for two
  puts. The node's id is mixed into the term, because the generator behind the replay seam is not a cryptographic one.
- **Both sides cut a page.** If only the answering side does, a full store that asks an empty one sends everything.
  A question also says how much the answer may hold, so a store on a link too slow for a page asks again for less, from
  where it was. Nothing counts messages: a pass has no last page but the end of the ids.
- **A wanted item is sent as it stands now, not as it stood when it was asked about.** Both stores work while a page is on
  its way. The first version skipped an item that had advanced or finished meanwhile, and the pass ended although the
  other store had never heard of it. *Copy first, then give way* rests on this rule.
- **A pass gets on only when its step is confirmed.** A refused log append or a lost message then costs a question, never a
  range that nobody compared.
- **A pass belongs to one life of the other store.** A store that is opened again may have lost what the pass gave it, and
  the pass would still end as over. So `Pass` is made with the other store's term, which a question, an answer and an
  acknowledgement carry, and another term is `PageError::OtherLife`: a new pass. A step also belongs to its own pass. The
  same term is the store's name for its present life in every later message (roles, replication).
- **The term does not change between filling and serving.** The mirrors have ended their passes with that term, and a new
  one would void them.
- **An answer and an acknowledgement are replies to their own request** (a random nonce). They carry no term of the store
  that asked, so another transport would have to add it.
- **A run that is taken whole is one change**, whatever gaps it fills: as one change for each gap, one honest run of
  1,000,000 completions was 500,000 log records.
- **What comes from another node is checked whole before any of it is used:** in order, apart, inside the range, no more
  than a page. Runs over one another made a question of 19 kB into 4,000,000 changes.
- **Entries and wants count against a message's bytes**, and one that is too large goes alone. `LARGEST_BODY` is what fits a
  frame that way; the companions' write doors must refuse more.
- **An advance is never announced without its content.** A page says that an item went on only by bringing it, so a store
  never gives up its copy for a word about another.

## For a companion

- A lane keeps a ticket (`Offer::Keep`) only while the item's completion is being logged. A leased item is dropped, and
  arrives again when its lease ends: every take looks at each kept ticket again.
- Whoever frees a kept ticket wakes the parked takes.
- The second part of `Ledger::answer` is logged and applied before the answer goes out. If the log refuses it, no answer goes
  out.
- `Ledger::receive` wants changes in id order, one an item; a replicated batch is sorted before it is sent.
- A page's types are built with `Ask::new` and `Answer::new`, then filled. `tests/item_ledger_outside.rs` does what a
  decoder does, from outside the crate: `#[non_exhaustive]` without a constructor shuts a companion out and no test inside
  the crate can see it.

## The log

`log.rs` has the format and the rules in its module doc; `store.rs` joins it to the ledger; `disk.rs` is the few operations
it asks of a disk.

- **A mark tells a crash from damage.** After a sync the log writes how far it reached. Damage before the last mark is a
  fault: every whole record is taken, the file is kept as `damaged-…`, and the store is told that its history is incomplete
  until `made_whole`. Damage behind it is what a power loss leaves: it is reported as `Cut`, and whole records behind it are
  taken all the same.
- **What a mark cannot tell.** A mark reaches the disk with the sync after it. So a fault of the disk in the last synced
  records looks like a crash, and the history is then called whole. A file that a rewrite or an opening made has its mark
  synced with it, so this never reaches further back than the last sync but one.
- **One sync at a time.** Linux tells one of the calls that sync a file of a failed write-back, and answers the next that all
  is well. Two at once could therefore say "synced" for what is lost. A caller that waits asks for what was written when it
  called, so all that wait share the next sync, and steady work keeps nobody waiting. A sync that panics is ended by a guard,
  and counts as failed.
- **A record's checksum covers its place:** fleet, store, file number and offset. A length that was hit is seen as damage and
  not as the end of the file, and a record of another file or place never counts. A checksum sees faults, not forgery.
- **Written, then held; never the lock while writing.** An advance or a completion marks its item, is written with the lock
  released, and is applied after. In between the ledger can only have gone up, so applying is right whatever happened. The
  mark keeps two callers from both being told that they finished one item.
- **After a failed sync no append is taken until a rewrite.** The kernel may have dropped the pages, and would call the next
  sync a success. The same for a write that could not be taken back, and for a rename that failed: it may have been done.
- **The log is rewritten from itself, not from memory.** A change may be written and not yet held. The copy runs while
  appends go on and catches up; appends wait only for the last at most 8 MiB, two syncs and a rename. If they come faster
  than it copies, it gives up and nothing has changed.
- **The head names the fleet.** `LogConfig::fleet` is 32 bytes. A file of another fleet, or one with a fleet where none is
  configured, and the reverse, is refused as `LogError::OtherFleet` with both ids, and nothing is changed. With a damaged
  head the records say it: none of another fleet's holds.
- **The format allows several files, and this version writes one.** Reading starts at the newest file that says it is a base
  and goes on through the numbers; a missing number is damage.
- **No fallback where the file is damaged while it is open:** a rewrite that meets damage fails and says so, and the log
  grows until the store is opened again, which takes what is whole.

## What it costs

Measured at 1,000,000 items in a release build, with an entry of the fields a tuple-space item has: 197 bytes without the payload; about 50 bytes for a
run where every neighbour ends at another hop, and one run in all where they end at the same one; 48 MB of ids and
fingerprints for a pass over two equal stores, which is why the digest is compared first.

## Tests

`log_tests.rs` runs a store on a simulated disk. A sync that did not happen leaves any subset of 512-byte sectors and of
name changes behind. The power goes at every effect of a run, and again at every effect of the opening after it; each effect
fails once, for a while and for good; a file is cut at every byte and has every bit turned. `tests/item_log_replay.rs`
replays a recorded run with a failed rewrite in it.


`src/item_ledger/tests.rs`. The plain rule (a map and the larger value) is written out beside the ledger and compared on
20,000 random pairs of stores. `the_order_is_the_models_and_every_pair_merges_as_it_does` holds the ledger to the numbers
the protocol's model uses. Each planted fault (one for each rule, 87) fails at least one test.
`a_pass_keeps_its_promise_while_items_advance_and_finish_at_both_stores` works at both stores between any two steps of a
pass; a test of two stores at rest cannot see what that one is for.

**Who serves, and how two stores become one:** [item-ledger-roles](item-ledger-roles.md). **On a live node:**
[item-ledger-driver](item-ledger-driver.md). **Not built:** the companions on top of it. **Not protected against:** a member that sends false
completions.
