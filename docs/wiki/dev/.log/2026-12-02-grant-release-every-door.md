## [2026-12-02] ingest | Every door that claims a grant's use gives it back on its own refusal before sending

`/mcp` and both A2A doors gave a claimed grant use back when the gateway refused before sending; the LLM doors, the raw
doors that decide a registered door kind (`/gateway/rpc/call`, scatter, the overlay's reliable emit), `/gateway/shard/emit`,
`/gateway/federation/call` and a companion's door (`gateway_record_execution`) claimed it the same way and gave nothing
back, so the retry was refused as used although nothing ran. Found by enumerating every caller of `ae_decide` (through
`ae_preflight`, `ae_preflight_door` via `door::decide`/`decide_raw`, `gateway_preflight`), not only the doors the
task named: the raw routes were believed to claim nothing, but a registered door kind's decision claims. The durable
rule: **a door that claims a use releases it exactly where it knows nothing was sent — an `Err` the gateway authored
(`GatewayDispatchError::refused_before_sending`, one exhaustive match), a scatter whose every target was so refused, a
shard emit with no provider, a federated call refused before any request could reach the partner — and never on a
reply, a timeout, or a refusal that may follow a failover** (a federated repeatable call's egress or pin refusal).
Not changed: the grant decision routes (no dispatch).

Review round 1 added: the overlay's pass gives its claim back when the kind's door refuses (a held-claim reuse,
`Settling::reuse_claim`, applies only when two decisions decide the same operation and resource — not the overlay's
two, so one grant covering both doors is not built); the in-memory
claim is dropped only when the signed release took; a federated repeatable call's egress or pin refusal is evidence
`unknown` and `sent: true`. Not built: the tuple-space and blackboard take/claim doors can refuse before the work
(`TupleError::NoProvider`, backpressure) and cannot give a use back — the `DoorPass` helpers are `pub(crate)`.

Pages: `dev/owner-signed-records.md` (the grant use marker's row: who releases). Outside the wiki: feature pages `grants.md`, `service-calls.md`; `deprecations.md`
§181; `CHANGELOG.md`.
