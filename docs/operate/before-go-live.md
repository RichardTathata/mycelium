---
theme: operate
---

# Before you go live

```mermaid
flowchart LR
  accTitle: Four checks before the first real traffic
  accDescr: First ask the program what it would refuse and what it does not enforce. Then try your own fleet with faults. Then practise the three things you cannot undo. Then walk through the list of what no program can check for you.
  A["① ask the node<br/>doctor"] --> B["② try it with faults<br/>test --faults"]
  B --> C["③ practise: restore,<br/>rotate, remove"]
  C --> D["④ check what no<br/>program can see"]
```

## What it is

The list to go through before a fleet carries real work. Every point ends in one of three ways: done, left out on purpose with the
reason written down, or not yet, which means you wait.

## Why it matters

The Riverside fleet ran well for a month, and then a disk failed. There was a backup. It had been copied while the node was writing,
and it did not start. Nobody had tried. Each point here is cheap today and expensive on the day you need it.

## When to use it, and when not

- **Use it** before the first real traffic, and again after you change certificates, the gateway or the number of nodes.
- **Read [what is proven](../operations/what-is-proven.md) first.** It says what the project has shown by test, and what not yet.
- **Not** for a trial on your own machine. [The first hour](../develop/first-hour.md) is enough there.

## How

### Ask the node

`mycelium doctor node.toml` starts nothing. It names every setting on which the node would refuse to start, and says for each
protection whether it is `enforced`, and if not, what is missing. A stem has its own:
`mycelium-stem --units units.toml -c node.toml --doctor`. Use that one for stems, since the first does not read the units.

On a running node, `GET /gateway/guarantees` gives the same report, with what your program attached in code. Anything that reads
`not_verifiable_here` is yours to check: the network, the clocks, the partner.

**Start production nodes with `profile = "secure-single-domain"`.** The node then does not start until its protections are in place,
and names each one that is not. It needs a
build with `gateway`, `tls` and `compliance`, and some protections come from your program and not from the file, such as the evaluator.
`doctor` says which. Nodes that talk to another organisation use
[`secure-multi-domain`](../features/multi-domain-profile.md). Without a profile, nothing of this is required.

### Try it with faults

`mycelium test --faults units/ --config node.toml` builds a small fleet from your own files, and then withdraws a key, restarts a
node, makes one go silent, and loses an answer. It tells you which protections held, and names the faults that it could not try
([the faults](../features/test-faults.md)).

### Practise what you cannot undo

| Practise | You are done when |
|---|---|
| restart one node, then all of them | they find each other, and the data is there |
| [restore a backup](persistence-and-recovery.md#restore) | the node starts from it, and a mandate that you had revoked **is still refused** |
| [change a certificate](../operations/cert-rotation.md) | no call failed |
| [remove a member](../operations/cert-rotation.md) | its connection is refused |
| [take back a mandate](../guide/21-mandates.md) while work runs | the work stops within the time you expect |
| form the fleet at its real size, on its real network | every node sees the others |

**Back up everything from one moment:** the data directory, the certificate directory, and the files where your program
keeps mandates and evidence ([what belongs together](persistence-and-recovery.md#back-up)). Stop the
node, or take one snapshot of the file system. A copy of a directory that is being written to may not fit together.

### Go through the list

**Who gets in**

- [ ] `allow_plaintext_mesh` is set nowhere. It lets a node start without certificates on a network that others can reach.
- [ ] Every node has its own certificate, and keeps it over a restart ([certificates](../operations/cert-rotation.md)).
- [ ] The key that signs certificates is on **no** node. Whoever has it can make new members. Use
      `mycelium tls issue` on another machine.
- [ ] Production and test have different certificate authorities. `mycelium tls show` names the fleet that a directory belongs to.
- [ ] You can remove a member. That takes a key of its own, made beforehand and kept on no node. **Every node lists it** in
      `membership_authorities`. On the day it is needed it is too late to spread it. Practise it on a test fleet
      ([remove a member](../operations/cert-rotation.md)).

**The gateway**

- [ ] `gateway_allow_unauthenticated` is set nowhere ([tokens and rights](../operations/rbac.md), [single sign-on](../operations/sso.md)).
- [ ] The gateway speaks HTTPS, itself or through a proxy ([gateway TLS](../operations/gateway-tls.md)). Otherwise tokens travel in
      the clear.
- [ ] You know what stays public in every case: `/health`, `/ready`, `/stats`, `/metrics`, the agent card, and a large payload for
      whoever holds its address (`/bulk/{id}`).
- [ ] If `/a2a` is open: a call without a credential is refused. You have
      [tried it](../features/a2a.md#check-that-nobody-gets-in-without-a-name).
- [ ] If nodes call out: `egress.allow_hosts` names where to ([confinement](../operations/confined-fleet.md)).

**What agents may do**

- [ ] Work that needs permission is checked **at the node that does it**, with `with_provider_enforcement`, and not only at the gateway
      ([provider enforcement](../features/provider-enforcement.md)).
- [ ] `with_durable_epochs` is set. Without it, a restart can bring back a mandate that was revoked
      ([mandates](../features/mandates.md)).
- [ ] You have decided whether you need a signed record of what happened ([audit](../audit/the-audit-trail.md)).

**What must not be lost**

- [ ] [Persistence](../features/persistence.md) is on, and every node has a directory of its own. In Kubernetes, one volume per pod.
- [ ] Writes that must survive a power cut ask for it, with `set_requiring_sync`. An ordinary write may wait in memory for a moment
      ([receipts](../features/durability-receipts.md)).
- [ ] You have decided whether the files on disk must be encrypted. Your program brings the cipher
      ([encryption at rest](../operations/crown-jewel.md)).
- [ ] Personal data can be deleted everywhere, also in a git mirror of the wiki, which keeps its history
      ([erasure](../audit/export-retention-erasure.md#delete-a-persons-data)).
- [ ] Nobody is woken up by `DeliveryUnknown` as if it were a failure. It means that nobody knows.

**What only one may do**

- [ ] Locks, leaders and decisions have a [fixed group of voters](../develop/agreeing.md#fix-who-may-vote), large enough to lose some.
- [ ] The thing that is protected checks the token of the lock and refuses an older one. Winning is not enough
      ([why](../develop/agreeing.md#protect-the-thing-itself)).
- [ ] You know what you do when a voter dies: bring it back **with its data**, or remove it. Never give its name to an empty node
      ([why](../operations/cert-rotation.md)).

**Running it**

- [ ] `swim_failure_detector` has the same value on every node, and you chose it. It finds a dead node sooner, and we
      advise it for more than about 100 nodes. Its messages are not authenticated, so have it on only where no machine but the fleet's can reach the port,
      and then give locks and leaders a [fixed group of voters](../develop/agreeing.md#fix-who-may-vote).
- [ ] The sizes fit your number of nodes ([tuning and scaling](tuning-and-scaling.md)).
- [ ] `max_inbound_frames_per_sec` has a limit, or has none on purpose.
- [ ] You have chosen the [control profile](stability-and-control.md). A node starts at `legacy`, and is there again after each restart.
- [ ] `/metrics` is collected, and [the alerts](../operations/metrics.md) are loaded.
- [ ] The load balancer asks `/ready` and not only `/health` ([watching the fleet](watching-the-fleet.md)).
- [ ] Somebody has used [`/gateway/diagnose`](diagnosing.md) before the first bad night.
- [ ] `role_concentration_pct` has an alert. One node that holds all the single roles looks healthy everywhere else.
- [ ] Every node runs the same release. `wire_version_refused` on `/stats` stays at 0
      ([upgrades](../operations/deployment.md#rolling-upgrades)).
- [ ] `cargo audit` is clean for what you build, or each exception is written down.
- [ ] For each [companion](../operations/companions.md) you use, you know what happens when the node that leads it dies.

## Limitations

- **Limitation:** `doctor` reads the file. It does not see what your program attaches in code; the report of the running node does
  ([doctor](../features/doctor.md)).
- **Limitation:** no profile checks that your network is closed, that clocks agree, or that a partner keeps its word
  ([the guarantee report](../features/guarantee-report.md)).
- **Limitation:** our test with 100 nodes runs in Docker on one machine, and the network there limits it. It says little about your
  network ([tuning and scaling](tuning-and-scaling.md)).

## Examples that show this

- [One kitchen, two doors](../examples/two-doors.md): a call without a name is refused where no token is asked for.
- [Look after a fleet with what it says about itself](../examples/operators-morning.md): the first two checks of this page, in one run.
- [A right ends while work runs under it](../examples/authority-drain.md): running work stops with its right.
- [The index](../../examples/README.md#the-capability-matrix): `coordination_integrity` shows why the token must be checked.

## Reference

- [Every guarantee](../reference/guarantee-catalogue.md), and which profile requires it.
- [What you do, and what the library does](../operations/shared-responsibility-matrix.md).
- [The checklist for a pilot with a customer](../operations/customer-pilot.md).
