# The roles of a companion's stores

↑ [companions](companions.md) · sibling: [item-ledger](item-ledger.md), the ids, pages and log it stands on

Code: `src/item_ledger/role/`; the rules are in the doc of `Machine`. The design's model is `mycelium-model/src/store.rs`, and
the machine is held to it by `mycelium-model/src/world.rs`. **No driver and no companion uses it yet.**

## The idea

One node serves, the others mirror it, and two that serve become one. **The machine is a pure function**: a driver tells it what
happened and does what it says. It has no clock, network, log or store. So any number of them run in one test against any
schedule, and each step can be compared with the model.

Three messages: `State` (what I am, asking the same), `Compare` (a question of a pass), `Values` (changes). `State` is the
probe, the digest compare, "ended", its confirmation, and "do you serve?".

## Decisions, and why

- **An advertisement counts while it is renewed**, by the reader's own clock that only goes forward (`Sight`). One peer whose
  clock is ahead draws every hybrid clock along. By their timestamps no advertisement would count then, and every node
  would take itself for alone.
- **"I see nobody" and "I am alone" are told apart by the node's own advertisement.** A node that does not find it takes no
  role and says `blind`; one that serves goes on. The cost: while nobody can see, nobody begins to lead.
- **List first, then the end.** New ids sort last, so a pass needs an end, and what changes after the end was read has to come
  by a list that was begun before. `mycelium-model`'s `feed` loses an item in each other order. An id leaves the list only
  when its message was answered and the item has not changed since.
- **"Ended" says one thing**: that store holds all that this mirror held. `Claim::knows` says the other direction. A log that
  refuses changes makes a pass one-sided, and it goes on: what a store holds it can always send.
- **A message names two lives**, the one it is for and the one it is from. A primary that lost its log may have sent something
  before it did. Its mirror took it, said "ended" to the new life, and the new primary would have served without the item.
  **The tie found this after 230,000 runs; the model had hidden it**, by not checking that property where late values
  were allowed.
- **A log that refuses ranks last**, before "holds something". Such a store copies before it gives way, like any other: to
  send needs no log. When nobody better serves, it lets go once a mirror has taken in all it holds.
- **Only a mirror that knew a store can say what it lost.** An empty mirror ends a pass at once, having nothing. A damaged
  store waits for one that had taken it in whole before, or for the operator to name the damaged file.
- **A mirror that has not taken in its primary fills before it serves.** New work reaches it before its first pass is over, so
  it can look up to date and still hold an item that was completed while it was away. It waits for that primary to come back
  and names it. After the fill limit it serves, still naming it, and then such an item can be offered again. The cost is a
  later takeover. A mirror that restarts while no primary is there does not know what it lacks, and does not wait for this.
- **After the doors shut, the leases go once more**, before the node calls itself a mirror. They count as told only with the
  item they are on.
- **A mirror that is behind rests as long as its last pass took**, so passes take at most half of the time.
- **Who may do what is asked in one place** (`may`), which says yes to every member. The doc of `Act` lists what a member can do.

## The tie, and what it does not see

`world` runs two or three machines through messages that are late, doubled or lost, logs that refuse, hangs and crashes, and
after each event asks the model to reach the same state in at most 8 of its own steps. **It does not see rules about time:** in
the model any limit may run out at any moment. Those are tested one by one in `role/tests.rs`. Leases, and what a pass
promises, are checked in the harness itself.

A difference is a finding about one of three: the machine, the model, or the harness. Twice the honest answer was that the
model allowed too little, and twice that a property was not checked where it mattered.
