# The item ledger — what two companions' stores share

↑ [companions](companions.md) · for [tuple-space](tuple-space.md) and [blackboard](blackboard.md)

Code: `src/item_ledger/`; its module doc is the statement of the rules. **Used by neither companion yet.** It is the first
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
- `Ledger::receive` wants changes in id order, one an item; a replicated batch is sorted before it is sent.
- A page's types are built with `Ask::new` and `Answer::new`, then filled. `tests/item_ledger_outside.rs` does what a
  decoder does, from outside the crate: `#[non_exhaustive]` without a constructor shuts a companion out and no test inside
  the crate can see it.

## What it costs

Measured at 1,000,000 items in a release build, with an entry of the fields a tuple-space item has: 197 bytes without the payload; about 50 bytes for a
run where every neighbour ends at another hop, and one run in all where they end at the same one; 48 MB of ids and
fingerprints for a pass over two equal stores, which is why the digest is compared first.

## Tests

`src/item_ledger/tests.rs`. The plain rule (a map and the larger value) is written out beside the ledger and compared on
20,000 random pairs of stores. `the_order_is_the_models_and_every_pair_merges_as_it_does` holds the ledger to the numbers
the protocol's model uses. Each planted fault (one for each rule, 87) fails at least one test.
`a_pass_keeps_its_promise_while_items_advance_and_finish_at_both_stores` works at both stores between any two steps of a
pass; a test of two stores at rest cannot see what that one is for.

**Not built here:** the log, leases, messages on the wire, roles. **Not protected against:** a member that sends false
completions.
