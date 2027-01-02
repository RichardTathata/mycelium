# The history of external effects, as 2.46.0 wrote it

Written by the released `v2.46.0`, never by this tree, and read by the tests of `src/effects/history.rs` and `mycelium-effects/src/sqlite.rs`. **Do not edit them.**

- `ledger.journal`: a `Reconciler`'s ledger with six payments. `pay-1` and `pay-2` committed, `pay-3` unknown, `pay-4` unresolved (left), `pay-5` failed, `pay-6` prepared: the process died
  between the send and the answer.
- `effects.sqlite`: a `SqliteDestination` with `order-1` and `order-2` committed, beside the application's table `orders`.
