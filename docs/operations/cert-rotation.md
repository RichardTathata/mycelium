# Mycelium — Hot Certificate / Identity Rotation Runbook

Operator guide to rotating a node's Ed25519 TLS/identity key **without cluster
disruption** (WS5; `tls` feature). Concept: the same key is the node's mTLS cert
key *and* its signing/identity key (`sys/identity/{node}`), so a rotation swaps
both at once. See [`../guide/09-security.md`](../guide/09-security.md).

---

## 1. What rotation does

`GossipAgent::rotate_identity(propagation)`:

1. Generates a new key + a fresh node cert **signed by the existing cluster CA**
   (the CA is *not* rotated), persisted to disk.
2. Publishes the new key's **certificate record**, `sys/identity-cert/{self}/{key}`: peers accept the new key because the
   fleet CA certified it, and for no other reason. The key history (`sys/identity/{self}`, `sys/identity-signed/{self}`) is
   published too; no key is trusted for being in it.
3. Waits `propagation` for that to gossip cluster-wide.
4. Atomically cuts over the active key + rustls configs. New gossip signatures
   and **new** TLS handshakes use the new key immediately. The connections this
   node made are closed once what is queued on them is written, and made anew
   under the new key; those its peers made to it stay (no listener restart).
5. **Retires the old key**: writes a record, signed by the new key pair, that the old one signs nothing more for this node
   ([§2](#2-what-happens-to-a-replaced-key)).

```rust
// node started with cfg.tls = Some(..)
let new_vk = agent.rotate_identity(std::time::Duration::from_secs(10)).await?;
```

### What `propagation` must cover

**The way of one record to your slowest peer:** the new key's certificate goes from node to node, and each checks it before it passes it on. On
connected, healthy nodes that is well under a second. What makes it longer is a peer that has a pile of frames to read first, a slow machine, or more
hops. 10 s leaves room for that.

| Chosen | What happens |
|---|---|
| long enough | every connected peer takes what the node signs with its new key from the first frame |
| too short | a peer without the certificate drops those writes. They come again by another path, or with its next state pull: every `health_check_interval_secs`, 10 s at the defaults, from one peer in turn. Without SWIM (`swim_failure_detector = false`) every `peer_eviction_intervals` of those, 30 s |
| too long | nothing, in a planned rotation. **After a theft it is time given away:** until the change-over every peer still trusts the old key, the thief's too |

**The end of the old key does not wait for it.** The record that retires the key, or calls it stolen, carries the new key's certificate and is taken by what
it proves itself. A peer that never had the certificate reads it, stops trusting the old key, and trusts the new one from then on. So after a theft choose a short
`propagation`, a second or two.

No `propagation` covers a peer that is away. It learns all of it, the end of the old key too, with its first state pull once it is back. Until then it trusts the
old key.

---

## The fleet, its CA and its id

A **fleet** is the nodes under one CA. `mycelium tls ca` founds one:

```bash
mycelium tls ca --out ./fleet-ca
# minted the fleet CA: ./fleet-ca/ca-cert.pem and ./fleet-ca/ca-key.pem
# fleet d2791bdb95db34ae1ab5e2cba82044fc113ac4f7509f4d2270dbe54bb84119fb
# keep ca-key.pem on this host; a node gets ca-cert.pem only, with a certificate from `mycelium tls issue`
```

The id is the hash of the CA's two keys, Ed25519 and ML-DSA-65, so nobody can make a first CA under your fleet's id. It is in
the CA's certificate and nowhere in the configuration. A successor CA has new keys and keeps the id.

`mycelium tls show <file or directory>` says what a file is: the fleet, the key's id, whom a certificate names, the days it has
left. It exits 1 when 3.0 refuses a file (each is marked), when the directory holds no certificate and no key, and when it holds
two fleets' certificates. A successor's id is that CA's claim, and it says so: the commitment of the CA before it confirms it.

### The endorsement, and what it costs

A node's certificate is signed by the CA's Ed25519 key alone, as TLS needs. Beside it the CA signs an **endorsement**, with both its
keys, over that certificate and the node's ML-DSA-65 key. `tls issue --node` writes it as a second block of `<node>.cert.pem`, so
**copy the whole file**; a node given the certificate without it refuses to start. In the fleet a certificate without a valid
endorsement gives its key no trust at all (`identity_cert_refused` on `GET /stats`).

A certificate with its endorsement is 5.7 KB, where the certificate alone is about 0.35 KB. It is the first frame on every
connection a node opens, and each node holds one for every key of every node twice, in the shared store and among the keys it trusts:
about 1.1 MB in a fleet of 100 nodes with one key each. Under `[persistence]` the identity journal holds them too, 65,536 at the
most, which is about 370 MB. Checking one takes about 0.1 ms, 0.03 ms of it for the certificate. A node checks each twice, once at
the connection and once where it judges the node's keys; a copy it has already checked costs a hash. (Release build on an Apple M-series laptop that was also doing other work; measure with
`cargo test --release -p mycelium-core --lib --features tls what_a_record_costs -- --ignored --nocapture`.)

### The issue list

`issued.jsonl`, beside `ca-key.pem`, has a line for each key the CA has certified: the name, the key's id, when it was **first**
certified, and when that certificate ends. The first date is in each certificate too, and ranks a name's keys: a later one replaces an
earlier one, and only a later one can revoke an earlier one, however often a certificate is made again.

- **Back it up with the CA's key.** Without it a consent key that was replaced can be certified again as if it were new.
- It refuses to be guessed at: a line that cannot be read refuses every issue. Put a whole copy back.
- **An entry dated more than five minutes ahead of this host's clock** refuses the next issue for that name, and for no other. Look at
  the clock first:
  - **This host's clock is behind.** Set it right, and issue again.
  - **It is right, and the entry was made while it ran ahead.** No peer believes that certificate before its date. But on that date
    it ranks above whatever you issue now, and could then end that key. So [revoke it as the CA](#when-the-node-cannot-the-ca-revokes)
    (the refusal names the key's id), carry the file into the fleet, and issue again. Leave the list as it is.
- **Five minutes is fixed here.** The CA's host does not know a fleet's `max_clock_drift_ms` (300 s by default). In a fleet that
  allows less, a certificate dated up to five minutes ahead is issued, and is believed once its date is within that fleet's bound.
- **A node refuses a certificate dated ahead** at its start, and names the date. The same two cases apply. A node that signs for itself
  goes by its clock and dates its key again: restart it once the clock is right.
- `tls commit` copies the list to the successor CA. If you issue under the old CA after that, copy it again before the successor's
  first issue.
- **One process at a time holds the list**, by a lock on `issued.lock` beside it. A command waits 30 s for another one, says so, and
  is then refused. A node that signs for itself waits 5 s at its start, and not at all at a rotation; it then goes on, with a
  warning, and puts its key on the list at its next start. The lock ends with the process that holds it: leave the file where it is.
- **A key the CA revoked** has a second line, with when, as what, from when and the reason you gave. It is never certified again,
  here or by the successor. The list does not know who ran the command: say so in the reason.
- `mycelium tls show` marks a certificate whose name has a newer key on the list beside it, or whose key the CA revoked.

### Renewing a certificate

A certificate can be made again for the same key, before it ends or after. Nothing else changes: no key file moves, nothing is
retired, and the key keeps its rank. On the CA's host, from the certificates alone:

```bash
mycelium identity revocations --records --format json --gateway https://10.0.0.3:9443 > ended.json   # at any member
mycelium tls renew --ca-dir ./fleet-ca ./issued --revocations ended.json --out ./renewed
```

- **Give it one file or a whole directory.** It renews the certificates of nodes, services and consent keys, and passes over keys and
  the CA's own. The new files have the same names. Nothing is written over: `--out` is another directory.
- **`ended.json` says which keys the fleet revoked and which members it removed.** The CA's host cannot see the fleet, so without
  the file the command asks you to say `--without-revocations`. A mistake there brings nothing back: the fleet counts a revocation of
  a key, whatever certificate the key has. The command prints how old the list is: make a new one for each renewal. Refused: a list
  from another fleet, and one of a single node (`--node`), which says nothing of the others.
- **Refused:** a key that a newer one replaced, one that was revoked, and another CA's certificate. Issue a new key for these
  (`mycelium tls issue --force`). **And a removed member**, which no new key helps: a removal is of the name, for good. The machine comes
  back only under another node id, with a certificate for that.
- **A certificate that has ended is renewed too**, and the command says that it had. So a fleet that was switched off for long comes back
  with the keys it has.

Then put each file in the place of the old one:

- **A node** takes it while it runs, at its next round of upkeep: a minute at the defaults, or `health_check_interval_secs` if that is longer. It logs
  the new end and publishes the certificate. Its sessions stay open. A file it cannot take changes nothing, and the log says why. A
  file with **another key** is a replacement and waits for a restart ([§2](#2-what-happens-to-a-replaced-key)).
- **A service**: publish it at a gateway with `POST /gateway/identity/client-cert`, as you did the first.
- **A node that signs for itself** needs none of this. It keeps its certificate in `<node>.own-cert.pem` beside its key, over
  restarts, and makes the next one when 60 days are left. If it lost that file and the CA's list, it makes a certificate that ranks as
  new; its peers go by the one from before while that is good, and the node publishes its own in time.

**Every certificate lasts 365 days**, a node's, a service's and a consent key's, and [no longer than the CA](#when-the-ca-ends).

**Every node says when its certificate is about to end**, from 60 days before: once a day in the log, from 14 days before as an error, with the file and
the command; as `certificate` on `GET /health`
(`state`: `ok`, `ending`, `ended`), as `identity_cert_days_left` on `GET /stats`, as the gauge `gossip_identity_cert_days_left`, and in
`mycelium doctor`.

**What an end does.** No peer believes what the key signs, and none opens a new connection to the node: the
peers count that as `ended` in `mesh_handshakes_refused_by_reason` and log the names in the certificate. That is the certificate's word
and no proof of who called: whoever kept a copy of a node's old certificate can cause the line after the node was renewed. The node runs
on, and **does not start again**. **Do not count on its open sessions**: nothing closes them at the end, but a
connection that carries no data closes after `writer_idle_timeout_secs` (30 s by default), and the next one is refused. A quiet node is
cut off within about that time. As long as a session stays open, what the node sends over it without a signature is still taken: signals, and the entries it answers a state request with. Nothing it signed before is lost: its [audit records](audit.md) and its
[knowledge records](../guide/23-knowledge.md#after-a-rotation-and-after-a-start) still count up to the end.

#### When a node's clock ran ahead

A clock a year ahead makes a good certificate read as ended, and that passes: once the clock is right the peers trust the node again within a minute,
with no restart and no new certificate. **What the node writes does not reach them before it is restarted.**

- **The running node goes on stamping ahead** after the clock is right, because its stamps never go back. No peer takes an entry that is stamped more than
  twice `max_clock_drift_ms` ahead, ten minutes by default: not its writes, nor its capabilities. **Restart it once the clock is right**, and then look
  at what it revoked meanwhile, below.
- **With `[persistence]` it keeps what it wrote meanwhile**, dated as of the restart: a later write wins over it, but so does it over what others wrote to
  the same key before the restart ([why](../features/gossip-kv.md)).
- **Without `[persistence]` what it wrote meanwhile is gone** with the restart, for no peer took it.
- **A key that was revoked there meanwhile is still trusted everywhere else.** In an emergency publish or carry a revocation at a member whose clock is right, and ask another
  member with `mycelium identity revocations --gateway <url>` whether it is there. A node whose clock is more than ten minutes **behind** takes no new
  revocation, and trusts the key until its clock is right.

On `GET /stats` of its peers `kv_stamps_refused` counts what they did not take: alert on it, and the node is caught in minutes.

#### Once a year

A certificate lasts 365 days. Renew all of them together, on one day a year that has a name in your calendar, at least 60 days before the first one ends:

1. **Take out what should no longer exist.** Move the certificates of nodes, services and people that have left out of the directory: the command renews
   whatever lies there.
2. Make the list of what the fleet revoked, at any running node, and run `mycelium tls renew` over the directory of certificates, as above.
3. Put each node's file in place. No restart. **Keep the old files until every node has taken its new one** (`GET /health`): a mistake, as a CA host whose
   clock was a year behind, is then undone by putting them back.
4. Publish each service's certificate at a gateway again. The service keeps its key and changes nothing.
5. Send each developer the renewed consent certificate. They [enrol it again](../features/consent-certificates.md), with the key they have.
6. `mycelium tls show ./renewed` says how many days each has, and every node's `/health` says so for its own.

**Certificates renewed on one day end on one day.** A renewal that everybody forgot stops the whole fleet at once, a year later. Spread the nodes
over the year, or make sure that somebody reads the alert on `gossip_identity_cert_days_left`: one of the two.

#### A fleet that stood still for more than a year

Each node refuses to start and says so: when its certificate ended, and what this host's clock says. **Look at the clock first.** A host that came up
with a wrong one reads a good certificate as ended, and starts once the clock is right. If the certificates have ended:

```bash
mycelium tls renew --ca-dir ./fleet-ca ./issued --without-revocations --out ./renewed   # on the CA's host; it needs no running node
```

No node runs that could give the list, so there is none to give. A key the fleet revoked and a removed member may so get a new certificate, and are refused all the same:
each node with `[persistence]` remembers who was removed and what was revoked. A fleet whose nodes keep nothing on disk forgot its revocations when it stopped, and
[needs a new CA](#whose-ca-and-which-fleet). Then put the files in place and start the nodes. A node with the CA's key beside it renews its own.

#### When the CA ends

A CA lasts ten years from when it was made, and no certificate lasts longer than its CA. In the CA's last year each renewal is shorter than
the one before, every node says once a day in its log when the CA ends, and after the end `mycelium tls issue` and `tls renew` refuse. What verifies certificates
does not read a CA's own dates, so this end is Mycelium's: held by every certificate under it. **A fleet cannot
take a new CA while it runs** ([what there is](#succeeding-the-fleet-ca-identity-and-lifecycle-i2--what-this-release-has-and-what-it-does-not-yet)): plan a stop, a new CA and new
certificates within that year.

### Whose CA, and which fleet

- **A CA or a key a 2.x release made is refused** at every start and by every command, and never converted
  ([the upgrade steps](../guide/deprecations.md#268-a-fleet-has-an-id-and-30-takes-only-a-ca-and-keys-made-for-it-300)).
- **Your company's CA cannot be the fleet's.** The mesh takes only a CA `mycelium tls ca` made. What people and services see on
  HTTPS can be your company's certificate ([gateway-tls.md](gateway-tls.md)).
- **A fleet started again with an empty store needs a new CA.** Under the old one, keys that were revoked and members that were
  removed would be accepted again, since the records that said so are gone.
- **A copy of the CA is the same fleet.** Give a staging fleet its own.
- **Two fleets' nodes do not peer.** The node that dials logs `other_fleet` with the first 16 digits of both ids and counts it in
  `mesh_handshakes_refused_by_reason`.

---

## 2. What happens to a replaced key

A key ends in one of two ways. Either way it ends at once for live use at every node the record has reached: a write, a vote, a
call, a grant, a role claim, a published fact or a TLS handshake under it is refused.

| | **Retired** | **Stolen** |
|---|---|---|
| When | whenever a newer key replaces it. The node writes the record itself | when you say so |
| What it signed before | stays the node's own: its audit records stand, linked by the new key | an audit record stands where a node saw it before that time, or on the node's own word ([audit](audit.md#3-verifying-evidence)); nothing else does |
| [Knowledge](../guide/23-knowledge.md#after-a-rotation-and-after-a-start) it signed | records dated up to the replacement count; its stream heads count once the application has sent them again | counts once the node has signed it again |
| You give | nothing | **the time**: the last moment the key was certainly safe |
| `GET /stats` | `kv_retired_key_refused` | `kv_revoked_key_refused` |

A few frames in `kv_retired_key_refused` after a rotation are its last writes, overtaken by the record. They come with the next
state pull. A number that goes on rising is somebody still using the old key.

**A node retires a replaced key at two moments:** at the end of `rotate_identity`, and at its first start with a new key, such as
after `tls issue --force`. Nothing is asked of you, unless an application of yours publishes knowledge streams (the table above).

- **With `[persistence]`** the node keeps the old key's certificate and the highest stamp it signed, in
  `{persistence.base_path}/identity/signed-stamps.jsonl`, and needs no peer to retire it. It is written a few times a minute while the
  node writes. Back it up with the rest of the directory.
- **Without it** the node finds its old certificate at a peer first. Until it does, and where it never does, **the old key stays good
  until its certificate ends**. Revoke it by hand if it matters: the same record, called stolen.

**What else ends with the old key:**

- **Grants and mandates this node signed.** Holders ask again.
- **Facts it published** (AgentFacts fields). They count again when the node publishes them under its new key.
- **Its role claim** is made again by the running node. After a restart, the application advertises it as it always does.
- **The old key file.** A node started with a key its own records say has ended refuses to start, by name. **A rotation cannot be
  taken back**: to undo one, issue a third key.

`mycelium identity revocations --gateway <url>` lists every key the fleet's nodes have ended, as that gateway counts them:

```text
10.0.0.7:7946  3f8a…  stolen since 2026-12-20T18:00:00Z  "laptop lost on the train"
10.0.0.7:7946  3f8a…  retired at 2026-12-26T09:31:07Z
```

It is `GET /gateway/identity/revoked` (scope `transparency:read`); `?records=true` adds each record itself, which carries both
certificates and proves itself.

### Compromise remediation — replace the key, then say when it was stolen (SOC 2 WS-B)

Replacing the key stops the thief: the old key is retired. **Calling it stolen says more**: that what it signed since a certain time may
not be the node's.

1. **Replace the key.** Where the CA's key is on the node: `rotate_identity`. Otherwise `mycelium tls issue --node <ip:port> --force` on
   the CA's host, copy both files, and restart the node.
2. **Say since when it was stolen**, at that node's gateway. **Its clock must be right, and if it ran ahead the node restarted first**: a revocation stamped more
   than ten minutes ahead reaches no other node. Check at another member that it is there: `mycelium identity revocations --gateway <url>`.

```bash
mycelium identity revoke --key <old key, 64 hex digits> --stolen-since 2026-12-20T18:00Z \
  --reason "laptop lost on the train" --gateway https://10.0.0.7:9443
```

The same over HTTP: `POST /gateway/identity/revoke` (scope `identity:write`, `compliance`) with
`{"revoked_key":"<64 hex>","stolen_since_ms":1797789600000,"reason":"…"}`. In code, `rotate_identity_on_compromise(propagation,
stolen_since_ms)` does both steps.

**The time is required and has no default**, because both mistakes cost something:

- **Too late**, after the theft: what a thief signed in between counts as the node's own, **and nothing can show it**.
- **Too early:** honest records the node signed after it lose their standing. They can be made again.

So in doubt give an early time: the last login or backup you are sure of, or the day before the first thing that looked wrong. An
earlier time can be given later and then holds. A later one changes nothing.

**What the time does today, and what not yet.** It is signed, kept by every node, and listed. The audit log is judged by it. No node yet compares the dates of
stored values with it ([what-is-proven](what-is-proven.md#what-a-stolen-revocation-does-not-do-yet)):

- values the stolen key wrote into the shared store **stay**, before the time and after it. Look for them and write them again;
- what the key signed stops verifying, and not only what came after the time. The audit log is judged by the time: a record stands where a node saw it five minutes before that, or
  on the node's own word ([audit.md](audit.md#3-verifying-evidence)).

### When the node cannot, the CA revokes

A node ends only its own **earlier** keys, and only with a key certified later. That is not enough in three cases:

- the thief has the key the node signs with **now**;
- the stolen key was certified later than the one in use, or is dated ahead by a clock that was wrong;
- the node is gone, and nobody can sign for it.

The CA certified all of these keys, and it outranks them all. On the CA's host:

```bash
mycelium tls revoke --ca-dir ./ca --node 10.0.0.7:7946 --key <64 hex digits> \
  --stolen-since 2026-12-20T18:00Z --reason "laptop lost on the train; A. Person" --out revoked-7.pem
```

`--key` is the key id that `mycelium tls show` prints for the certificate, or the key as `mycelium identity revocations` lists it.
For a key that is not on the CA's list, give its certificate with `--cert`. For a key nobody stole, `--replaced-at` retires it.

**The file changes nothing until a member has it.** Hand it to any one of them, from any host:

```bash
mycelium identity carry revoked-7.pem --gateway https://10.0.0.3:9443
```

Over HTTP it is `POST /gateway/identity/carry` (scope `identity:write`) with the file as the body. The file holds nothing secret and
proves itself, so carry it to a second member if you like. The members keep it, and write it back if somebody deletes it.

**If it is the key the node uses now**, issue the new one first, so the node is not away for long:

1. `mycelium tls issue --node <ip:port> --force`, and copy both files to the node.
2. `mycelium tls revoke` for the old key, and `mycelium identity carry` to a member. From here on every member refuses the node.
3. Restart the node. It starts under the new key.

Members stop talking to a node as soon as its key has ended, so **the node may never hear of it from them**: it runs on alone and
logs refused connections. Carry the file to that node as well, if it is yours and still runs. It then logs that its key was revoked,
and refuses to start with that key again.

**What it does to revocations the stolen key signed.** They stand, whatever time you give. A thief can write any date into one, so
the node's own cannot be told from the thief's, and a key that was once called stolen must not come back. It costs little: the stolen
key can only have ended keys certified before it, which the node had replaced already. **A key you issue afterwards is out of its reach.** If the
thief ended an older key that was still in use, issue a new one for it.

There is one exception, for **a key dated ahead** by a clock that was wrong. If the time you give is before the date in its
certificate, nothing it ended stands, so it cannot end the key in use when its date comes. For such a key give the present time or
an earlier one. **Do it before that date comes.** After it the CA cannot tell that the key was dated ahead, and raises the time to its date:
if the thief has ended the key in use by then, that stays ended, and you issue a new one.

**What a wrong time costs here:**

- **Too early:** the history the key signed counts for nothing in any case. The earlier the time, the more honest records will be
  dropped once [cut-offs are applied to stored values](what-is-proven.md#what-a-stolen-revocation-does-not-do-yet). A time
  before the key was first certified is raised to that moment, and the command says so.
- **Too late:** what the thief signed before it will then count as the node's own, and nothing can show it.

In doubt give an early time. A time given later adds a second record; the earlier time holds.

**With a successor CA.** `tls commit` copies the list, so the successor does not certify the key again. The file itself is signed by
the old CA: carry it while the fleet still trusts that CA. Members that counted it keep it. A member that trusts the successor alone
does not count it, and does not need to: the key has no certificate it would believe.

**If the CA's own key is stolen**, this gives the thief nothing new. Whoever has it can already issue a certificate for any node;
now they can also revoke any key. Neither is repaired by a revocation: the fleet needs a new CA.

**Who may revoke otherwise** ([revocation-authority.md](../design/revocation-authority.md)): only a key of the same node, which the fleet CA
certified, and **first certified later** than the key it ends. So a thief holding an old key cannot end the new one. The record
carries both certificates and is judged by them as they were issued: it goes on counting after they have ended.

**The audit log of a node that revoked its key** goes on by itself: the rotation sealed a record under the new key on top of it, and a restart goes on from there.
**Stop a node cleanly before you give it a new key while it is down**: after a crash and a new key, up to ten minutes of its last audit records read `not_linked`
([audit.md](audit.md#3-verifying-evidence)).

**What revocation does not protect against — read before relying on it:**

- **A CA holder.** In the development posture (`auto_cert_dir`) `ca-key.pem` sits beside every node's
  key and rotation needs it: any member, or anyone who compromises a host, can issue a certificate dated
  *now* that outranks every key of any node. A certificate dated past the clock plus the skew bound is
  ignored (`identity_cert_future`), which stops "for ever", not "now". A CA compromise is the same in
  any posture. The guarantee `id.revocation_authority` reports `not_configured` while the CA key is on
  the node.
- **The secure posture cannot rotate** (`rotate_identity` needs the CA key). Recovery there is
  **re-issue only**: `mycelium tls issue --force` a new certificate (`--force` because it replaces the node's key and
  every pin a partner holds for it), restart the node with it, then call the old key stolen.
- **A thief who has a node's current key** can end that node's older keys, with any time, and so discredit their history. The CA's
  revocation of the current key does not undo it: what a key ended stands, whatever the time, unless the key was certified after the
  time you give.
- **The node itself, for its own records.** A node goes on accepting its *current* key for itself after that key was revoked, by the
  CA too: a call its own gateway sends to a tool on the same node is still served, until the node rotates or restarts with another
  key. Every other node refuses the key once the revocation reaches it. So restart the node with a new certificate, or stop it.
- **Anti-entropy** entries carry no author and no signature, so a revocation cannot reach them. (An unsigned
  `Data` frame is refused at every TLS node since row F2 — `deprecations.md` §40.)
- **A node whose certificate does not name it** (no `mycelium://<node>`; `tls issue` never makes one) is trusted for
  nothing by its peers: none of its keys signs anything they accept.

**Who can end a node's keys:** the node itself, under a key it was certified for later; and the fleet's CA, for any key of any node,
with the node running or not. No other member can, whatever it writes.

**AgentFacts across a rotation.** The facts edge (`/.well-known/agent-facts.json`) re-signs the
document with the node's *current* key on every fetch, so a partner pulling after the rotation
verifies against the new key; a partner that cached the previous document within its `ttl_secs`
still verifies it against the key it was signed with (`SignedFacts::verified_as_stated`). The domain board's fields count again once
the node publishes them under the new key, inside the fleet and outside it. **A partner that pins a node's key needs the new one from
you.**

### A member that goes down: restore it with its state, or retire it — never reissue it empty

A node's identity is its `NodeId`, and `mycelium tls issue` can reissue its certificate off-node — but for
a member of a **consensus electorate group** (guide [04 § Discovery is not an
electorate](../guide/04-consensus.md#discovery-is-not-an-electorate)) the identity is not the whole
member. Its acceptor memory — the ballot it promised, to whom, and the value it accepted, per slot — is
on its own disk (`sys/consensus-accepted/{node}/{slot}`, fsynced before a promise or vote leaves since
2.32.0) and is read back once at start by `prewarm_accepted`. **An electorate member must configure
`[persistence]`** — without it nothing is on disk, the node answers anyway, and the hazard below recurs on
every restart. Nothing checks the store is the one the
member had: started under the old `NodeId` over an **empty or older** store, it answers as a fresh
acceptor — it can promise a ballot it had already promised past, or report no acceptance where it had
accepted — and a quorum that counts it can decide a **second value** for the slot. Decide, before
touching the identity:

- **Restore** — same `NodeId`, same certificate or one reissued off-node, **and** its persistence
  directory `{persistence.base_path}/{node_id}/kv/` (`snapshot.bin` + `wal.bin`) at its **latest** state,
  copied quiesced ([deployment.md § Backup & restore](deployment.md#backup--restore)). Safe; nothing to
  migrate. An older copy is the empty-store hazard with a shorter reach — every promise and vote after
  the copy is forgotten. Anti-entropy does not close it: a peer's copy of this node's own record does
  reach a fresh store, but the acceptor's memory is loaded once at start, so the copy is not in the
  running acceptor until the next restart, and the node's first own answer overwrites it by LWW.
- **Retire** — the directory is gone, or you cannot show it is the latest: do **not** reissue the
  identity. Remove the member (below) and count the group one member smaller for good — and leave its
  `grp/` entry alone: the proposer's door refuses every proposal on a group whose live roster differs from
  the electorate's members (`ElectorateMismatch`), so tidying the dead member out of the group stops it.
  Migrating the
  group into a successor — declare the successor naming it, retire it, complete — is the third branch
  ([guide 04 § Discovery is not an electorate](../guide/04-consensus.md#discovery-is-not-an-electorate)),
  while the group still has its majority.
- **Removal forecloses restore.** The ledger is monotonic — there is no un-removal — and a removed
  `NodeId` is dropped at every connection whatever certificate it presents, so a restore after a removal
  is a *new* member under a new identity, and the group has still lost one. Sign the removal only once
  you know the state is gone.
- **A lost majority** is not repaired by any of this: a disaster-recovery genesis forced from the
  survivors' durable records is not built ([what-is-proven.md](what-is-proven.md), the third table).

### Removing a member

A node ends its own keys. **Removing** it is for somebody else to say: an *authority*, a key pair that every node of the fleet
lists. For a member of an electorate read the section above first.

> **A removal cannot be undone.** The name never joins this fleet again. The machine comes back only under another name, without what
> it held as a member of an electorate.

**Once, before you need it**

1. On a host where no node runs, make the key:

   ```bash
   mycelium authority keygen --ca ca/ca-cert.pem --out authority/
   ```

   It prints `pair:` and 64 hex digits. The directory holds the key, the fleet it is for, and from now on a list of all it signs.
   Keep it as you keep the CA's, offline and with a copy, and **not beside the CA's key**: whoever holds it can remove every member.
2. List it on **every** node, and restart them:

   ```toml
   membership_authorities = ["pair:…"]
   ```

   A node that lists none removes nobody. `mycelium doctor` names an entry that is no such id, or is there twice; a start refuses it.
3. Keep the CA's key **off every node** ([below](#issuing-node-certificates-off-node--the-ca-key-stays-with-you-idca_key_off_node)).
   A node that has it can give a removed member another name and a certificate.

**To remove one**

1. Sign it, with the keys the node is known to have had. Every node adds the ones it knows itself.

   ```bash
   mycelium authority remove-member --authority authority/ --node 10.0.0.7:7946 --cert old/10_0_0_7_7946.cert.pem \
     --reason "its disk was sold" --out remove-7.txt
   ```
2. Read `remove-7.txt`, or have a second person read it. The text says what the signed record below it says, letter by letter, or no
   node takes the file; a name shows a letter from outside ASCII as its number. `mycelium authority show` checks that anywhere.
3. Hand it to **any** running member, from any host: `mycelium authority carry remove-7.txt --gateway <url>`
   (`POST /gateway/authority/carry`, scope `identity:write`). It is in force there at once, and the others follow.
4. **Look at every node**: `removed_members` in `mycelium identity revocations --format json --gateway <that node>` lists it, and
   `standing` says which key signed it. Carry the file to each that lacks it. A node whose store is full takes nothing in from the
   others, and `carry` says so (`"stored": false`) where the node you hand it to could not pass it on.

Each node that has counted a removal keeps it: in its journal, so over a restart, and against a member that deletes the record from the
shared store. Nobody can put something in its place beforehand, since its key there holds the record's own digest; and where a member
deletes it in a way that cannot be undone, a node that knows writes a copy beside it. **Two ways back in remain:**

- a node **without `[persistence]`, or whose journal is lost**, knows after a restart only what the store holds;
- a node that **joins** while no copy is in the store, or had not read the record yet when a member deleted it, does not know of it until
  a member that does writes the next copy, at its next start or round, a minute apart. A member that deletes each copy at once can draw that out for as long as it is a member.

A node that **was away** when a member was removed learns of it as it learns everything, from the first member it reaches: until then,
usually a second or so, it would still speak with the removed one.

So run with `[persistence]`, keep the files, and carry each one to every node you add, at its own gateway (`mycelium authority carry <file>
--gateway <its url>`), before anything relies on it.

**The authority's own key**

| What happened | What to do |
|---|---|
| A node was rotated, or its certificate renewed | nothing: a node's key signs no removal |
| The person who held it is gone | nothing: what the key signed stands while nodes list it |
| You want another key | `keygen` a new one; list both on every node; `mycelium authority sign-again --authority new/ --from authority/ --out again/`, and carry each file. Each node keeps what either key signed. **Before you take the old one off a node's list**, see under `standing` in `mycelium identity revocations --format json` from that node that everything the old key signed is there from the new one too: what rests on the old one alone falls with it |
| **It was stolen** | [the four steps below](#the-authoritys-key-was-stolen): what it signed falls, the thief's removals and yours, and yours are signed again beforehand |

<a id="the-authoritys-key-was-stolen"></a>**The authority's key was stolen.** In this order, so that the members you removed are out for as
short a time as possible:

1. `mycelium authority keygen` a new key, and `mycelium authority sign-again --authority new/ --from authority/ --out again/`. It reads
   **your** list, not the thief's, and takes from it only what your key signed. Read the files: they are what will stand.
2. On every node, put the new key **in the old one's place** on the lists: one edit.
3. Restart the nodes. All the old key signed falls with it. This is the one way a removal is undone.
4. Carry every file to **the first node that is up**, at once, and look at every node as above.
5. **Policies:** a node that had counted one of the old key keeps that capability closed until the new key has spoken of it. So sign one
   also for a capability of which only the thief had spoken, with `--open` if anybody may provide it. **With two authorities on the
   lists**, look at what the other one had said too: once the stolen key is gone, its older policy is in force again, and an old
   `--open` opens the capability. Sign again for those as well.

**A newcomer without the journal is open in that gap**: a node that joins, or lost its journal, lets anybody provide a capability until it
has read the new key's policy for it.

**A gap is left** for members you had removed: from a node's restart until it has the new records, it takes a member you had removed for one. The member needs a
certificate that has not ended, and a key that no revocation names, so where you revoked its keys as well
([above](#compromise-remediation--replace-the-key-then-say-when-it-was-stolen-soc-2-ws-b)) it stays out. If the thief has done nothing yet that hurts, go by *You want another key* instead: it leaves no
gap, and the old key counts until you take it off.

**Not covered:** gateway bearer tokens that the removed member held are a separate revocation ([rbac.md](rbac.md)). Design record:
[member-removal.md](../design/member-removal.md).

### Issuing node certificates off-node — the CA key stays with you (`id.ca_key_off_node`)

By default a node re-signs its own certificate at every start with the fleet CA's **private key**, which
must therefore be in its certificate directory (and is minted there when absent). The removal argument
above (C5) rests on the opposite: a node that holds the CA key could mint a removed member a new
identity. The guarantee `id.ca_key_off_node` holds only for a node that starts from a **pre-issued**
certificate and the CA **certificate** alone:

```bash
# on the issuer's host, where ca-cert.pem + ca-key.pem live (never on a node) — minted there once:
mycelium tls ca --out ./fleet-ca          # refused if ./fleet-ca already holds a CA; needs hard links (not FAT/exFAT/some SMB)
mycelium tls issue --ca-dir ./fleet-ca --node 10.0.0.7:8080 --out ./issued   # --force to replace a key issued before
# → issued ./issued/10_0_0_7_8080.cert.pem and ./issued/10_0_0_7_8080.key.pem
#   fleet d2791bdb95db34ae1ab5e2cba82044fc113ac4f7509f4d2270dbe54bb84119fb
# on the node: copy both plus ./fleet-ca/ca-cert.pem (the certificate only) into its directory, and
[tls]
auto_cert_dir = "/var/lib/mycelium/tls"      # holds ca-cert.pem; no ca-key.pem
cert_pem      = "/var/lib/mycelium/tls/10_0_0_7_8080.cert.pem"
key_pem       = "/var/lib/mycelium/tls/10_0_0_7_8080.key.pem"
```

With `cert_pem` set, `start()` loads the CA certificate and the node's certificate and key, needs no CA
key, looks for none, and **never mints a CA** — a missing `ca-cert.pem` is an error naming the path, and
`cert_pem` without `key_pem` is refused by name. Nor does a node make a CA when `ca_cert_pem` names one whose key is not in
`auto_cert_dir`: it refuses to start. Rotation (§1) then means **re-issuing**: `generate_rotation`
needs the CA key and errors without it, by design. The startup report resolves `id.ca_key_off_node` as
`enforced` only on such a node; `secure-single-domain` **rev 2 (v2.21.0) requires it** — a node under
the profile whose certificate was minted on-node refuses to start, naming `id.ca_key_off_node`
(announced in v2.20.0, one release ahead, per the plan's G12). The issuer's `mycelium` binary needs
`--features tls`; without it `tls ca` and `tls issue` exit 2 saying so. On unix every private key is written `0600`,
every certificate `0644`, and a directory these steps (or a node) create for them `0700`, whatever the umask; a
directory that already exists is left as you made it. **A key file that is a link stays one**: a rotation, or `tls issue --force`,
replaces the file the link names, and a link to nothing is refused by name. A node at start, and `tls ca` / `tls issue`, warn when the
directory or its `ca-cert.pem` is writable by group or others, naming the `chmod` to run (`chmod 700 <dir>`,
`chmod 644 <dir>/ca-cert.pem`); missing parents are created `0700` too. `tls ca` holds the `ca.lock` a starting node
takes. A `ca-key.pem` without `ca-cert.pem` means one of two things, and every door names which: beside `ca.lock` or a
`.ca-*.mint-*` / `.*.tmp-*` temporary it is a creation interrupted between its two files — nothing was issued from it,
so remove the key and those files and create the CA again (`tls ca` also clears stale temporaries itself); with no
such marker it is a **lost certificate** — the key may have issued every node's certificate, so copy `ca-cert.pem`
back from any node and never delete the key. A node starting over a lone key refuses, naming the state, rather than
minting a new CA over the fleet's. For a federation partner, `mycelium tls pin
<cert.pem>` prints the hex SPKI SHA-256 of a gateway's certificate — the value the partner's client pins
([federation § Encrypting the link](federation.md#encrypting-the-link-tls-pinning)).

### Succeeding the fleet CA (identity and lifecycle I2) — what this release has, and what it does not yet

Replacing the fleet CA live, by a pre-committed successor, is row I2 of
[`identity-and-lifecycle.md`](../plans/identity-and-lifecycle.md). **This release does not run a succession**: there
is no `tls succeed` and no successor-signed record yet, so a CA compromise is still recovered by re-issue under a
new CA and a restart of every node. What this release changes, and an operator should know:

- **The commitment, and a node's pin of it** (2.41.0; `deprecations.md` §120). The first step of a succession is
  the **old CA's own promise**: on the issuer's host,
  ```bash
  mycelium tls commit --ca-dir ./fleet-ca --successor ./fleet-ca-2
  ```
  mints the successor CA into `./fleet-ca-2`, with new keys and the same fleet id, and writes `./fleet-ca/ca-commit.pem`, signed with the old CA's two keys. A CA
  commits **once**; a second run is refused. Copy `ca-commit.pem` — that one file, never a `ca-key.pem` — into each
  node's certificate directory (`[tls] auto_cert_dir`). At its next start a node checks the commitment against the
  root it trusts, **pins it** under `auto_cert_dir/succession/` — one file per committing CA,
  `pin-<sha256 of that CA's certificate>.pem` — and from then on refuses any other commitment from that CA. `tls commit` syncs the successor's files, the commitment and their directories to disk before it returns;
  copy the file to nodes only after it has. What to know:
  - **the audit history, before the old CA is dropped.** Once no node trusts the old CA, a node that did not see the records signed under it cannot check
    them, and no setting changes that. So first let every node that must be able to check the history be up for ten minutes, with `[persistence]`, or export
    the history with its certificates ([audit.md](audit.md#after-the-fleets-ca-was-replaced)). An evidence file taken now can be checked for good with the old CA's certificate
    (`mycelium audit evidence`), so keep that certificate;
  - a node holding a commitment needs `[persistence]`, and refuses to start without it, naming it;
  - **the node's certificate directory must be on a file system with hard links** (FAT, exFAT and some SMB mounts
    have none): a pin is published by hard link, so that "the first commitment from this CA" cannot be replaced by a
    second start. Without them the node refuses to start when it would pin, naming the link error — starting again
    does not help; move `auto_cert_dir` to a local disk;
  - a file the node cannot read as a commitment (damaged, empty, a file with a key in it) or one a CA it trusts did
    not sign **refuses the start**, whether or not the node already holds a pin: fix or remove the file;
  - a commitment from a CA the node does not trust (yet) refuses the start on a node with **no pin**. On a node that
    **holds a pin** it does not: the node starts, pins nothing from it, warns by name and shows
    `ca_commitment_file_untrusted_ca: 1` on `GET /stats` (see *the next succession* below);
  - **do not copy `ca-commit.pem` to a node first started on the successor's files** (one provisioned after the
    cutover, or recovered by re-issue under the successor). Its only root is the successor, the commitment names the
    old CA as its signer, and the node refuses to start naming an unknown predecessor. Such a node needs no
    commitment: remove the file;
  - a node pins from that file **only**. Nodes also republish what they pinned at `sys/ca-commit/{node}/{predecessor}`, and each
    compares the copies it sees with its own pin: `ca_commitment_conflict` on `GET /stats` rising above 0 means two
    different commitments signed by **the same CA's** key exist — an operator's mistake, or a stolen CA key. Compare
    the file on that node with the issuer's; do not remove a pin to make the count stop. A copy no trusted CA signed
    is `ca_commitment_unverified`, not a conflict. `ca_commitment_scan_skipped` above 0 means a scan does not read
    every copy at once (some are too large to be a commitment, or there are more than 1,024 under the prefix): someone
    is writing junk there. Each scan goes on from where the last stopped, so a genuine copy behind the junk is still
    read — later, by `n / 1,024` scans — and the junk should be removed;
  - **the next succession.** A pin is per committing CA. Once a node trusts the successor, the successor's own
    commitment to *its* successor is pinned the same way, from the file you place, beside the first pin; nothing has
    to be removed. Placed too early — while the node does not yet trust the successor — it pins nothing: the node,
    which holds a pin, starts all the same, warns by name and shows `ca_commitment_file_untrusted_ca: 1`, and reads
    the file again at its next start, so it is pinned at the first start after the node has cut over. (A node with
    no pin at all refuses to start on such a file.) The same reading, `ca_commitment_file_untrusted_ca: 1`, with a
    different warning, is a file naming a CA the node **already pinned from and has moved past** that differs from
    that pin: the node can no longer check that CA's signature, pins nothing, and says so — compare the file with the
    issuer's; `ca_commitment_pins` on `GET /stats` is the number of pins a node holds;
  - **changing a commitment that was made by mistake** (the successor's key was lost before the succession ran).
    There is no command for it, on purpose: a second commitment from the same CA is what a stolen key produces.
    On the issuer's host, move the old `ca-commit.pem` and the lost successor's directory aside, then run `tls
    commit` again — it refuses only while `ca-commit.pem` is there. On **every** node that pinned the old one,
    remove **that CA's pin file** (`succession/pin-<sha256 of the CA's certificate>.pem`; the refusal and the start
    log name it), place the new file and restart. Remove the file, not the directory. The pins of **later** CAs are
    untouched; a pin of an **earlier** succession stands only through the pins after it, so removing one from the
    middle of a chain makes the older ones unplaceable too — the next start refuses and names every one of them at
    once, and they are removed with it. **The abandoned commitment does not go away**: it is
    validly signed and has no expiry, any member can republish it under `sys/ca-commit/`, and every node that pinned
    the new one will count it as a conflict for good. After a deliberate change, `ca_commitment_conflict` at 1 on
    each node is the expected reading, and a second distinct conflict is the alarm;
  - **an empty or damaged `ca-commit.pem` on the issuer's host** (a crash while `tls commit` ran) is refused by the
    next run, which says so. It names no successor and no node can pin from it. If no node was given a commitment
    from this CA, remove it and the successor directory that run made and run `tls commit` again; if one was, copy
    that node's file back;
  - a pin confers no trust by itself: nothing a node trusts changes until a later release's phases act on a record
    the committed successor signs. From that release on, `succession/` will also hold the node's phase, so removing
    it will be a larger act than it is today.

- **The fleet root file holds exactly one certificate.** A node whose `[tls] ca_cert_pem` names a file of two or more
  certificates — or, started from `cert_pem` with `ca_cert_pem` unset, whose `auto_cert_dir/ca-cert.pem` holds two —
  **refuses to start**, naming `tls.ca_cert_pem`, the path and the count. Before, only the first was read
  and the rest were ignored without a word, so removing the others changes nothing about whom the node trusts:
  ```bash
  # keep only the fleet CA's certificate (the first one, which is the one a node before this release used)
  openssl x509 -in /var/lib/mycelium/tls/ca-cert.pem -out /var/lib/mycelium/tls/ca-cert.pem.one && \
    mv /var/lib/mycelium/tls/ca-cert.pem.one /var/lib/mycelium/tls/ca-cert.pem
  ```
  A `cert_pem` holding a chain is unaffected, and so is the `ca-cert.pem` of a node that holds its CA key on-node
  (no `cert_pem`) ([`deprecations.md` §111](../guide/deprecations.md)).
- **`mycelium tls ca` names the fleet and the generation.** A CA it mints has the subject
  `CN=Mycelium fleet <16 hex> CA generation 0`, the first 16 digits of the fleet's id; a development node's own CA too. Two
  fleets' CAs therefore never share a name, and a certificate presented to the wrong fleet is refused as `other_fleet`, with
  both names.
- **The reload path exists, inside the library.** A node on `cert_pem` (no CA key) can take a certificate for its
  current key under another root set without a restart, and every cached judgment of a certificate is re-made when
  the roots change. Nothing in the node or the CLI drives it yet; I2's next PR adds the successor-signed record, the
  phases (widen, cut over, narrow) persisted under `auto_cert_dir/succession/`, and this section's procedure.

### Authenticated identity — whose key a node trusts

**A node is trusted by its certificate record alone**: `sys/identity-cert/{node}/{key}`, a
certificate the fleet CA issued that names the node. No key is trusted because an identity record carried it, a first sighting
included, whatever the setting below says. A node sends its record first on each connection it makes, and the peer checks
it before it reads what the node signed. A peer to which the record is new passes it on to its own peers, ahead of the node's
writes, so the first writes of a node that joins are taken as they arrive. A write that overtakes the record all the same, on
another path, or whose record was lost on a connection that had just failed, is refused, logged as `identity not yet received`, and comes with the next state pull: within
`health_check_interval_secs` × `peer_eviction_intervals`, 30 seconds at the defaults.

**What `require_identity_proofs` still decides** (`true` by default) is which keys enter a node's
**history** set, which only audit verification reads. An older key signed older audit records, so they are kept to verify those.

- With it on, a node takes a key history only from the **sealed** record, `sys/identity-signed/{node}`: the keys and their proof in
  one entry. The older pair, `sys/identity/` and `sys/identity-proof/`, is not enough, because the two can arrive in either order.
- With it off, a member can write its own key into another node's history, and audit records it then forges for that node verify.
- Rejections are counted in `identity_anchor_conflicts` on `/stats`.

```toml
require_identity_proofs = false     # or GOSSIP_REQUIRE_IDENTITY_PROOFS=0 (a strict boolean); inert without [tls]
```

**The limit.** The history of a node nobody here has met is still taken on first sight, from a record signed by its own key. No
key in it is trusted for anything a node does now, but audit verification reads it, and an audit record carries no proof of when it
was signed: so for a node this one has not met, records a member forged today verify as well as old ones do. Verify a node's audit
chain at a node that has met it.

---

## 3. Verify a rotation went cleanly

```bash
# The identity entry grows by one 32-byte key per rotation (current ‖ priors).
# Peers' audit verification of this node must stay green across the rotation:
curl -s -H 'Authorization: Bearer <audit-token>' \
     "http://PEER:PORT/gateway/audit?node=<rotated-node>" | jq '.streams[0].standing'
# → only `attested:…` entries: `linked_by_current_key` for the records before the rotation, `current_key` from the link record on
```

Expectations during/after rotation:
- **No dropped frames**, no connection loss (existing sessions persist; new ones
  use the new cert).
- Peers' `audit_verify(rotated_node)` stays `Ok` across the rotation: the node seals one record, target `audit/key`, that puts its history under the new key.
- A peer that was offline during the window picks up the new key via
  anti-entropy on reconnect (the retained set means the old key still verifies
  any backlog signed before the cutover).

---

## 4. Failure modes

| Symptom | Cause | Fix |
|---|---|---|
| `rotate_identity` → `InvalidField { field: "tls" }` | node has no `GossipConfig::tls`, or no cluster CA on disk | enable tls; rotation requires an established CA (`ca-cert.pem` + `ca-key.pem` in `auto_cert_dir`) |
| peers briefly reject the node's new-key frames | the change-over came before the new key's certificate | a longer `propagation` ([what it must cover](#what-propagation-must-cover)). They take them once the certificate is there, and what they dropped comes with their next state pull |
| `sys/identity/{node}` entry growing over time | by design — the full key history is retained (32 B/rotation) so old signatures verify | none needed; rotations are rare. If ever a concern, prune keys older than your audit-retention horizon |
| rotating away from a compromised key, old signatures still verify | retained-key design (option B) | remove the member (§ Removing a member) or, as the heavier fallback, re-issue the CA / rebuild trust), not just rotation |
