## [2026-12-27] ingest | Tests that could pass without testing, and tests that asked for speed (#1117, #866, #1149)

- **#1117:** the last two forgeries sent once are sent until the verifier's reader has them (`forgery_reaches`, `unsigned_forgery_reaches`). With every forgery
  lost on its way, the certificate test passed before and fails now.
- **Strict suite on four slow cores (2027-01-01):** of the failures looked into, one was a fault of the product: twelve seat claims at once could all be refused
  (`rival_wait` zero; `claims_made_at_once_do_not_all_lose`). The others asked for speed. What replaced a time: the name of the answer, the lease of the seat, a clock that is
  set, the lateness of a thread beside the runtime, and whether a request arrived late or never.
- **#866:** a signature check in a debug build took 0.4 ms, mostly the unoptimised build; the three signature crates are optimised there now.
- **A long wait is right for what a fault would never bring.** It hides nothing then; for a bound that is itself the claim it does.
