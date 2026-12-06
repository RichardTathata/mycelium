## [2026-12-05] ingest | #897: the bind-`:0`-and-release idiom came back in 42 sites; now gated

**The failure.** `tests/causal_closure.rs` failed once in the v2.41.0 release gates with
`Io(Os { code: 48, kind: AddrInUse })` at a node's start. Its `free_port()` bound `127.0.0.1:0`, read the port and
dropped the listener. That number is in the OS ephemeral range, which every other `bind(:0)` on the host is served
from (on Linux, every outbound source port too), so something else can hold it before the node binds.
[testing.md](../testing.md) had recorded the idiom as gone from `tests/` (Run 39), but nothing enforced it.

**Enumerated:** the gate's own scan of origin/main, plus a review of every `bind(…:0)` and `free_port`. There were
42 release sites:

| Where | Sites |
|---|---|
| root `tests/` | 2 |
| `mycelium-reason` | 16 |
| `mycelium-wiki` | 6 |
| `mycelium-agentfacts` | 3 |
| the gateway-free and tls-free crates | 2 |
| `mycelium-core`'s dead-port tests (writer 3, swim 1) | 4 |
| examples | 7 |
| two shell harnesses' Python one-liners | 2 |

Beside them were 3 deliberate holds (a busy port planted while the code under test tries it) and 8 hard-coded
harness ports in 16000..32000:
- CI's Keycloak (18090);
- the community smoke's mock (18434);
- the consent check (19461);
- the coordinator-comparison and three-arm runners (29100, 31000…63000).

Listeners a test keeps and serves on were left alone.

**Fixed:**
- `alloc_port` where `test-util` is reachable. The gateway-free and tls-free crates gain it as a dev-dependency
  feature; `test-util = []` turns nothing else on.
- `tests/support/ports.rs`, included by `#[path]`, for the root crate's tests and the examples.
- The refusing band 15700..15799 for a port that must refuse (`refusing_port`).
  - A socket held bound and never listening was tried first. It fails on macOS, which drops the SYN rather than
    refusing it.
  - A free port inside `alloc_port`'s range was the second version. #901's review moved it out of any allocator's
    walk.
- A held, never-read UDP socket for a SWIM node that must not answer.
- A bind-verified 16000..32000 pick in the two scripts. It exits 2 by name if python3 fails.
- The hard-coded ports moved below 16000, into bands recorded in testing.md § Ports.

**The gate:** `scripts/check-port-release.py`.
- It reads each bind with the next six lines joined.
- It names temporaries, named sockets dropped or used as a tail expression, `.map(|l| l.local_addr())`, Python
  `bind((h, 0))` + `getsockname` (a closed listener included), JS `listen(0)` + `close`, and port literals in
  16000..32000 in scripts and workflows.
- Deliberate holds are listed as `path:function:rule xN` in `scripts/port-release-baseline.txt`, not by an inline
  marker. A count that rises fails, and a site outside any function cannot be listed.
- #901's second review added the hand-written `free_port` (port copied out, socket dropped at the function's end),
  the one-line block, compose `"NNNNN:8080"` mappings and attribution by brace containment. The `.rs` port
  literals in 16000..32000 are #904.

**Evidence:**
- Run on origin/main, the gate names 53 lines: the 42 sites, the 3 holds and the 8 port lines. On the branch it
  names none new and counts 3 baselined.
- The gate's `--self-test` plants 30 shapes and checks 4 attributions. Of #901's review's 18 shapes, 17 passed the first version of the gate
  (bc28b38b); the block-tail form was the one it already caught.
- The mechanism test plants a listener on an `alloc_port` number and the node's start fails with `AddrInUse`.
- The unforced race was not reproduced.

**Found on the way.** On macOS an outbound connection's source port does not block the node, because its listener
sets `SO_REUSEADDR` and `SO_REUSEPORT`. The same options make a cross-process `alloc_port` collision silent: both
nodes bind (testing.md § Ports).

**Left for #895:**
- the in-process tests that dial fixed dead ports in the ephemeral range (`src/lib_tests.rs` 40000–41999,
  `mycelium-reason/tests/reason.rs` 59999);
- the writer's self-connect guard.
