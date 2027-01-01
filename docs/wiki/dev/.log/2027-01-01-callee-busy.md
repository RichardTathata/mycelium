# A node that is full says so (#1230)

- A call dropped at a full receiver queue is answered `busy`: gathered for 5 ms, one signed frame for each caller. The cost of a refusal does not
  grow with the number of refused calls, so a flood is not made worse by its answers.
- It is a negative, and the caller acts on it by sending again. So it is signed under `[tls]`, unlike a reply: a made-up one runs a call twice.
- `deliver` had to say more than "dropped": a kind can have several receivers, and an observer's queue is no receiver. `busy` only if none took it.
- The bulk handler limit was a second place that dropped a call in silence. It tells its caller the same way.
- It explains the calls that a burst of 1,000 lost without a trace at the caller: `signal_handler_drops` had counted them all.
- The review (four must-mends): the signed word named a correlation nonce, which any frame can hold, so a relay could have the callee sign that a running call had
  not run. Now it names the call's own frame, which the seen-set takes once. Two `bulk_serve`s of a kind: busy only if none took it. A mirror's sends pause at `busy`.
- Asked whether the seen-set's 60 s is a floor: it was not. Stamps came from the HLC's last value and cutoffs from the wall clock, and a small window went below 60 s.
  Mended in `seen.rs` (`collect`, `now_ms`, `AT_LEAST_MS`). A node's call to itself entered no nonce of its own either; it does now.
