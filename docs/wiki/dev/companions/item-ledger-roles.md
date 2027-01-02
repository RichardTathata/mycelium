# The roles of a companion's stores

↑ [companions](companions.md) · siblings: [item-ledger](item-ledger.md), the ids, pages and log it stands on ·
[item-ledger-driver](item-ledger-driver.md), what runs it

Code: `src/item_ledger/role/`; the rules are in the doc of `Machine`. The design's model is `mycelium-model/src/store.rs`, and
the machine is held to it by `mycelium-model/src/world.rs`. [The driver](item-ledger-driver.md) runs it on a node. **No companion
uses it yet.**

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
- **Beside a damaged store the one that lost nothing takes the role**, whatever the operator configured. A damaged store that
  fills never serves by itself. So a node that lost nothing and holds something does not follow it: it would wait for ever, as
  both did in the first version. The damaged one follows it, brings what it has left, and is whole again once it holds all that
  the one holds which serves. Order: whole with items, damaged, empty.
- **What is lost then.** It takes in the salvage first, up to the fill limit. It still lacks what the other accepted after the last
  change that got here, and lost with the file: items that callers were told are accepted, and completions, so some items may be
  offered again. Whether there was any, nobody can say, so `Status::lost_at` and `Warning::Lost` name every damaged node that may
  have served. One that was a mirror of this node, and had given it all it had, is not named: what it lost is here. Unless it served
  since, on the far side of a cut: this node cannot know that, and says nothing.
- **Nobody copies from a damaged store that fills.** An empty node would hold the salvage, look whole, serve, and hide the loss.
  Where only empty or damaged nodes are left, the operator names the file. The others then follow that one.
- **A node that comes back makes one pass before it opens**, whatever its log holds, if a node is in sight that may know more: a
  mirror, one that reads its log, or one that stands for the role with a history. A log is some seconds old by then, and what was
  finished in them would be offered again; a rolling restart is just that. It says to them at once that it leads, and they begin
  their pass on that message, so it costs messages and no looks. One that it has not heard of it cannot wait for.
- **A store that fills opens in a look alone.** A mirror's "my pass is over" and its last "yes" each ask the driver for a look at once. Before it the driver reads the messages that wait,
  64 at most, and the look reads the advertisements. So one that has begun to serve meanwhile is followed, and no store opens beside one that it could know of. It used to open as the last answer
  came. A message that is still on the wire nobody can read: two can begin at one moment yet, and become one.
- **A primary whose look is late asks again.** It was stopped for longer than its advertisement counts, or the machine slept, so a
  mirror may serve, and may have finished what it would hand out. It makes the same pass over the mirrors in sight, in the same term,
  and opens after it (`Counters::woke_late`). Late by either clock counts: a steady one may stand still while a machine sleeps. In
  between the store refuses callers by itself, as nobody has looked. This ends the time in which both serve after a stall. What the mirror had not heard
  of when it took over is handed out twice all the same.
- **How often a node has written is counted for the node and never falls.** What an earlier life wrote is removed while the present
  one runs. Counted by what is in sight, the number would fall, and the present life would not be believed for as long.
- **The wait has two limits.** 100 s in which nothing new came: what a mirror takes, or that it is slow to take it, is no
  progress, as this node is as ready without. And for a node with a history 300 s in all, though it is still given something:
  it can serve, and the rest comes while it does. Then it opens, and names who is missing. In 3,000
  simulated runs a store opened so beside a mirror it had heard of in 3 without damage, and in 2 of these handed items out twice;
  with damaged logs in 18 and 6. A mirror whose answers take almost a look can hold it up for as long as the second limit, 33 looks of 10 s
  in one case. A node with a history does not
  wait for a mirror that says it is empty. An empty one does: that mirror may have been given something since.
- **One whose log refuses leaves the role to another.** Beside a node that lost nothing, holds something and can take in work, it
  says so at once and is a mirror. Beside none it serves what it has, but **only after it has waited to its limit** for those in
  sight that may know more. An empty one whose log refuses leaves the role to whoever holds something, also if that one's log
  refuses too: it can keep nothing of what it is given.
- **One whose stamps are far ahead of another store's says that it takes in no work** (`accepts: false`), and the rule above does the rest. Past twice the drift
  bound the other does not apply what it writes (`Hlc::admit`), so the two see each other one way only, and only the one that is ahead can know it. `Sight::ahead_of`
  compares stamps and not clocks: stamps are what is refused, and they stay ahead when a clock is set right. It begins at three quarters of *one* bound, since the
  other's own stamps may have been drawn one bound along, and ends at half. Only a store that could serve counts, so the one furthest behind of those never yields.
  **Yielding needs calls that get through**, and under `[tls]` or from a node with an HTTP port they do not: each is dated, and `gateway_caller::verify_at` refuses a date past one
  drift bound as `stale`. Then a slow store serves beside the other, and a fast one yields and stays an empty copy. This is a stated limit, not a case the machine handles:
  a store that stopped on `stale` would stop the one that has the items in favour of one that cannot get them, and a refusal is not signed, so any member could cause it.
- **What is below the highest term heard of a node is late, and is refused.** A replayed message of an earlier life would hide what
  the present one holds. But a node without a log whose clock was set back draws a lower term for its present life. Its
  advertisement tells the two apart: only a life that goes on writes it again, and from then on, a look later, it is believed. Messages
  never count for this, however often they are repeated. Two old advertisements that arrive late in a row do look so, but only while the
  present life misses its turn, and until it writes next.
  Otherwise its mirror would not know it for two minutes, and take the role beside it.
- **What that pass costs.** Each question covers up to 4,096 entries and waits for the answer to the one before. Stores in step with
  100,000 items take 25 round trips, 4.7 MB and about 10 ms of computing: some 25 ms at 1 ms a round trip, and **1.3 s at 50 ms, plus
  the time to carry the bytes, at every restart**; ten times that with a million items. Nobody serves meanwhile. Questions of one pass
  cannot be under way together today: an answer may cover less than was asked, and the next question starts where it ended. That is
  a matter of the pass (`page.rs`), not of what carries its messages.
- **A mirror that has not taken in its primary fills before it serves.** New work reaches it before its first pass is over, so
  it can look up to date and still hold an item that was completed while it was away. It waits for that primary to come back
  and names it. After the fill limit it serves, still naming it, and then such an item can be offered again. The cost is a
  later takeover: with a primary that died just after the mirror came back, up to 6 looks and the fill limit of 100 s (3
  looks until its advertisement lapses, 2 that it is missed, and one to act). A mirror that restarts while no primary is there does not know what
  it lacks, and does not wait for this. The same wait follows for a mirror whose list was given up, or that knew only an
  earlier life of its primary: neither holds all of it.
- **What lands at a mirror and is not from its primary takes "ended" back.** A caller's write, or one from the primary before,
  may reach the disk after the role has changed. The driver reports it then too. The mirror makes another pass at once.
- **The fill limit counts from the last progress.** Otherwise a large store on a slow disk serves with a part of its items.
- **A node that is not seen can still be heard.** A link may carry one way only. The better of two that serve says so to the
  other after three looks, and what a node says in a message counts as seen, if it came after its advertisement was gone. One
  that stopped says nothing more, so a clean stop is taken over as fast as before. A mirror asks its primary before it takes
  the role from one that is out of sight.
- **One that stops says so, and asks a mirror to serve.** A primary that stops shuts its doors, sends its mirrors what they lack, then
  every lease, and then its last message: that it leaves this life. It asks one mirror, which has taken in all of that life and to
  which nothing is on its way, to serve; that one checks the same of its own store, and takes the role at once.
  - **If no mirror holds everything, it asks nobody.** They wait as after a death. The node that stopped is usually back before that
    and brings what they lack; one that opened at once would offer finished work again.
  - One that cannot serve, as it stops too, says no, and the next is asked. **One that does not answer has no second:** it may serve by
    now.
  - The message is for one life. Twice it counts once, and from an earlier life not at all.
  - A mirror that stops says nothing: nobody waits for it.
- **A primary steps down only for a mirror to which nothing is on its way**, and tells every mirror of its leases, since another
  than the heir may take the role. A mirror that is behind drops the lease of an item that it does not hold, so the items that it
  has not been sent go along; of the others only the lease goes. One message at a time to each, three times at most; one whose log
  refuses is told again at the next look.
- **A lease is in memory, and may be lost.** Then an item is handed out again while its first worker still has it. It happens when
  the one that takes over restarted after it was told, or when no message got through to it. It ends once the former primary
  has made its first pass as a mirror. "No second grant" holds at rest.
- **A mirror that is behind may take the role from the heir.** The heir is only whom the old primary waited for; the mirrors rank
  by their own order, and one whose list was still on its way does not know that it lacks something. It offers finished items
  again until a pass has told it.
- **After the doors shut, the leases go once more**, before the node calls itself a mirror. They count as told only with the
  item they are on.
- **A mirror that is behind rests as long as its last pass took**, so passes take at most half of the time.
- **Who may do what is asked in one place** (`may`), which says yes to every member. The doc of `Act` lists what a member can do.

## The tie, and what it does not see

`world` runs two or three machines through messages that are late, doubled or lost, logs that refuse, hangs and crashes, and
after each event asks the model to reach the same state in at most 8 of its own steps. **It does not see rules about time:** in
the model any limit may run out at any moment. Those are tested one by one in `role/tests.rs`. So it
cannot see a limit that never comes, by which a primary filled for ever: `the_limit_holds_for_the_last_question_too` holds that,
and `what_a_mirror_takes_does_not_keep_the_doors_shut` and `a_store_with_a_history_opens_after_the_total_limit` the two limits. Leases, and what a pass
promises, are checked in the harness itself.

A write is applied and told to the machine in one step, at any later time: that is what a driver does, and what let the tie see
the two ways to a false "ended". Told apart from the write, as it was first, the whole rule could be taken out unnoticed.

A difference is a finding about one of three: the machine, the model, or the harness. Twice the honest answer was that the
model allowed too little, and twice that a property was not checked where it mattered.
