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
Not changed: the take/claim doors of the tuple space and blackboard (their work ran), the grant decision routes (no
dispatch).

Pages: none in the wiki changed. Outside the wiki: feature pages `grants.md`, `service-calls.md`; `deprecations.md`
§179; `CHANGELOG.md`.
