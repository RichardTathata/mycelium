# Control profiles — the shadow-mode rollout runbook

*v3 item 4 · `docs/design/adaptive-stability.md` §7 (profiles — shadow before enforcement), §2 (the decisive
rule), §8 (detection, not prevention — except the ledger). The Phase E exit item "shadow-mode rollout
documented".*

> **Four things are called "profile" in Mycelium, and none implies another** (realignment repairs A1):
>
> | Name | What it decides | Set by | Read |
> |---|---|---|---|
> | **guarantee profile** (also called the startup profile) — `dev`, `secure-single-domain` | the guarantees a node **refuses to start without** | `GossipConfig::profile` / `GOSSIP_PROFILE`, at start | `guarantee_report()`, `GET /gateway/guarantees` |
> | **domain profile** — `Open` · `Enforced` | whether this mesh runs as a federated **domain**: `Enforced` requires TLS and refuses SWIM at `validate()` | `GossipConfig::domain_profile` / `GOSSIP_DOMAIN_PROFILE`, at start | [federation.md](federation.md) Step 0 |
> | **control profile** — `Legacy` · `Observe` · `EnforceLocal` · `EnforceAllocated` | how the node's **governors act** on what they observe | `set_control_profile` / `POST /gateway/govern/profile`, at runtime | `GET /gateway/govern` |
> | **consensus policy** — quorum, lease, ballot | how **one operation** is agreed | the caller, per proposal (`ConsensusConfig`) | the operation's result |
>
> A node can run `secure-single-domain` with its governors at `Legacy`; a control profile at
> `EnforceAllocated` says nothing about whether a given proposal used a majority quorum, nor about
> whether the mesh is a federated domain. A deployment that needs each states each. One per-component
> mode is unrelated despite the word: the action evaluator's evidence profile (guide 20).

A node runs its governors under **one control profile**, set at runtime and taking effect on each
governor's next pass — no restart, no config-struct change:

```rust
use mycelium::control::Profile;
agent.set_control_profile(Profile::Observe);   // default: Profile::Legacy
let p = agent.control_profile();
```

Over the gateway (scope `govern:write` to set, `govern:read` to read; per node, like every govern route):

```bash
curl -H "Authorization: Bearer $TOKEN" http://node:8080/gateway/govern | jq .control
#  { "profile": "legacy", "would_hold": 0, "opacity_releases_spaced": 0,
#    "tuning": { "profile": "legacy", "held_by_spacing": 0, "held_by_settling": 0, "settled_unknown": 0 } }
curl -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
     -d '{"profile":"observe"}' http://node:8080/gateway/govern/profile
#  { "ok": true, "profile": "observe", "was": "legacy" }
```

The names are exactly `legacy` · `observe` · `enforce-local` · `enforce-allocated`; anything else is `400` and
changes nothing — a typo never steps the ladder down. Scrape every node for the fleet picture: there is no
central view.

## The ladder

| Profile | What changes | What to watch |
|---|---|---|
| **`Legacy`** (default) | nothing. Today's governors, untouched: the membership governor's cooldown and hysteresis as before, the tuning gate without spacing or settling, the opacity boundary without release spacing, the provisioner's install rights admitted whatever the ledger says. The control contract is **not consulted** | the ordinary tripwires (`membership_flaps`, `opacity_oscillations`) |
| **`Observe`** | the contract is **evaluated and counted, and nothing is held**. The confidence predicate records what it *would* have held; the tuning gate and the opacity boundary count what spacing and settling *would* have held; the provisioner counts installs the ledger *would* have refused and still records the rejection in the ledger. Behaviour is `Legacy`'s | `control_would_hold_count()` · `tuning_governor().{held_by_spacing, held_by_settling}` (would-holds under this profile) · `opacity_releases_spaced()` · `Provisioner::rights_would_refuse()` · the ledger's `rejections()` |
| **`EnforceLocal`** | **Tier A**: budgets on this node's own actuators. The predicate holds speculative scale-up and routine scale-down on an uncertain view (never shedding, never rescue); the tuning gate holds a change inside its spacing or while its last change is unseen at the knob; the opacity boundary holds a release inside its spacing (never a shed). Rights-backed bounds are still *counted only* | the same counters, now meaning *held*; `settled_unknown` for knobs that never read back |
| **`EnforceAllocated`** | **Tier C**: everything in `EnforceLocal`, and ceilings backed by **allocated rights** — the provisioner refuses an install the ledger says the node holds no unit for, recording `admission.rejected` beside it | `Provisioner::rights_refusals()` · `rights/head/{holder}` in the medium (the node's signed claim) |

Each step up adds enforcement; nothing below it changes meaning. The counters keep their names across
the ladder — under `Observe` they count what would have been held, under an enforcing profile what was —
so a graph does not jump when the profile does. `GovernorSnapshot.profile` and `control_profile()` say
which reading you are looking at.

## The rollout

1. **Stay in `Legacy` until you have the counters in a dashboard.** A profile change with nobody watching the
   tripwires is a change nobody can judge.
2. **Move to `Observe` and live there.** The record's words: *this is where a deployment lives until its own
   traces show the rules are right*. Watch, for at least the longest cycle your fleet has (a membership
   cooldown, a tuner interval, the slowest install):
   - `control_would_hold_count` rising steadily → the predicate would be holding routine actions on a view
     it considers stale: either the fleet really is that partitioned, or `ConfidenceBound` is too strict — loosen it with `control_max_staleness_ms` / `control_min_peers_heard` (`GOSSIP_CONTROL_MAX_STALENESS_MS` / `GOSSIP_CONTROL_MIN_PEERS_HEARD`; defaults 30 000 ms / 1; read at start, so a restart applies it) — every governor builds its bound from these (`ConfidenceBound::from_config`). Until 2026-09-26 the default was hardcoded and this sentence had nothing to turn for
     your health-check interval. Loosen the bound *on evidence*, not the rule.
   - `held_by_spacing` rising fast → the advisor recommends faster than the spacing admits; that is the
     spacing doing its job. `held_by_settling` rising → knobs are slow to read back; check the applier.
   - `opacity_releases_spaced` rising → a boundary that would flap; the release spacing is worth having.
   - `rights_would_refuse` rising → the node runs more installs than it holds units for. Under
     `EnforceAllocated` those installs will be refused: allocate first, or accept the refusals.
3. **Move to `EnforceLocal`.** Only the node's own actuators change. Watch for the *same* counters — they now
   mean held — and for the effects: a group that stops leaving on a partition, a knob that changes at most
   every other tick, a boundary that releases no sooner than its spacing.
4. **Move to `EnforceAllocated` only where rights have been allocated** (`RightsLedger::allocate`, the
   provisioner's `with_install_rights`).
   The setup, which no other page shows: open the node-local journal, allocate a right, hand the
   ledger to the actuator —
   ```rust
   let mut ledger = RightsLedger::open(data_dir.join("rights.journal"))?;   // src/control/ledger.rs
   ledger.allocate(Right { holder: holder.clone(), resource: "installs".into(), units,
                           allocated_by, term, state: RightState::Serving, valid_until_ms }).await?;
   provisioner.with_install_rights(ledger, holder, "installs", signing_key);   // mycelium-wasm-host
   ```
   The head it publishes at `rights/head/{holder}` is signed for the node's fleet, so the node needs a `[tls]` identity; without one the
   head goes out unsigned, a claim nobody can check, and a warning says so once.
   If `allocate` answers `NotDurable`, do not give those units to anybody else: the change may be on disk. Every further
   change is then `Unsettled` until you drop the ledger and open it again, which reads what is there.
   The journal is **node-local, never gossiped**, and belongs in the backup set beside
   `auto_cert_dir` ([deployment.md § Backup & restore](deployment.md#backup--restore)). An unallocated node under this profile is refused every install —
   visibly, which is the point, and not what you want by surprise.

## Rollback

Set a lower profile. **Rollback disables new enforcement admissions and deletes nothing**: a right already
held is honoured until it is released, expires or is revoked; the ledger's journal is never truncated by a
profile change; the counters are never reset (compare two readings). A held action becomes admitted on the
governor's next pass.

## What the profile does not touch

The membership governor's cooldown and the opacity boundary's hysteresis are *today's* breakers and stay on
under every profile — they are what `Legacy` means. The companions' admission bounds
(`docs/operations/admission-control.md`) are the companions' own, Tier B, and not gated by the node's
profile. The mandate fence (`docs/design/scoped-mandates.md`) is authority, not control, and is never a
profile question.
