# The unit file

A **unit file** says what one part of your fleet offers, what it needs, and what it may do. It is a TOML file, one for each unit. You write only the sections that you need: a file with one `[[capability]]` is complete.

- [Declare your fleet](../operate/declaring-a-fleet.md) shows how files like this describe a whole fleet, and how to check them.
- [A fleet that grows](../develop/a-fleet-that-grows.md) shows the sections for machines that install things.

**A name that the file format does not know is refused**, with its name, in every section. So a spelling mistake never makes a limit disappear. Only in `attrs` you choose the names yourself. In TOML, each key has a line of its own.

Check your files before you use them:

```sh
mycelium wire-check units --library artifacts
```

A file that cannot be read gives exit code 2 and the name of the field. [What else the check finds](../operate/capability-lifecycle.md).

## Who reads which section

| Section | A stem | An agent in Python or TypeScript, through a gateway | `wire-check` |
|---|---|---|---|
| `principal` | checks its form | gets it back in the answer | uses it as the name of the unit |
| `runtime` | does not use it | does not use it | says what this kind of agent can do, and what not |
| `[[capability]]` | offers it, for as long as it runs | offers it | counts it as an offer |
| `[[requirement]]` | announces the need | announces the need | looks for an offer that fits |
| `[[group]]` | defines it | defines it | looks for members |
| `[[lane]]` | only logs it | reported as not enforced | looks for the other side |
| `[[mandate]]`, `[[rule]]` | only logs them | reported as not enforced | checks each call against them |
| `[hosts]` | installs | refused, 422 | asks who could install what |
| `[[presence]]` | keeps the number of providers | refused, 422 | asks if somebody could |
| `[[activation]]` | runs it after a file was installed | refused, 422 | does not read it |
| `[[serve]]` | offers the model | refused, 422 | counts it as an offer |
| `[[schedule]]` | refused | refused, 422 | asks who could run it |

- **Rules are enforced by a node whose own configuration names the unit**, in [`[authority]`](../features/declared-authority.md). It takes the rules of that one file, in their order.
- **A schedule runs where its work is:** in a Rust program with `GossipAgent::run_schedule`, or in an agent that holds `GET /gateway/schedules/run` open ([recurring work](../features/recurring-work.md)).
- The program `mycelium` reads no unit files. `mycelium declare` sends them to a gateway.

## `principal`

Who the unit is at a gateway, such as `"token:shop/orders"`. It is a text, and may be left out. It links what you declare with what the fleet later reports. It is no address. If it is there, it must not be empty.

## `runtime`

What the agent is written with: `"python"`, `"typescript"`, `"strands"` or `"langgraph"`. Without it, the unit is a Rust program. `wire-check` then says what [this kind of agent](adapter-contract.md) can do and what it cannot. Nodes do nothing with it.

## `[[capability]]`

Something that the unit offers.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `ns`, `name` | text | required | The two parts of its name, such as `llm` and `inference`. Neither may have a `/`. `locality`/`self` is taken |
| `probe_url` | text | none | An address to ask if the service is alive. An answer 2xx keeps the offer up. Without it, it counts as alive. Only Rust programs that call `run_capability_probes` ask. A stem does not |
| `probe_timeout_secs` | number | `3` | How long to wait for that answer |
| `ttl_secs` | number | `30` | How often the offer is repeated, 1 to 3600 |
| `attrs` | table | empty | What a caller can choose by: text, numbers, true or false, or `{ version = "1.2.0" }` |
| `schema_id` | text | none | The form of what goes in and out. A caller who asks for one gets only that one |

```toml
# examples/units/semantic_coordination/agent-b.toml
[[capability]]
ns       = "compute"
name     = "gpu"
ttl_secs = 30
schema_id = "acme-render/v1"
  [capability.attrs]
  vram_gb = 24
```

## `[[requirement]]`

Something that the unit needs.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `ns`, `name` | text | required | What it is called |
| `schema_id` | text | none | Exactly this form |
| `attrs` | table | empty | What the offer must have. A plain value means *equal to*. Otherwise one of `eq`, `ne`, `gt`, `gte`, `lt`, `lte`, and never two at once. Values of different types never fit, and a whole number and a decimal number are different types |
| `ranking` | table | none | Which to take first: `attribute`, and `order`, which is `"ascending"` or `"descending"`. An offer without the attribute comes last |

```toml
# tests/fixtures/units/coop/worker.toml
[[requirement]]
ns   = "depot"
name = "intake"
  [requirement.attrs]
  capacity = { gte = 50 }
  [requirement.ranking]
  attribute = "capacity"
  order     = "descending"
```

**For each name, a node can need only one thing.** Two requirements with one name and different conditions in a unit are refused at the start of a stem, and by the gateway with 422 `requirement declared twice`. `wire-check` reads such a file all the same.
If two different units on one node do it, nobody refuses: the one declared last counts.

## `[[group]]`

Nodes that belong together because of what they offer.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `name` | text | required | Without a `/` |
| `filter` | table | required | Who is in it. The same fields as a `[[requirement]]` |
| `provides` | list of tables | empty | What the group offers as soon as it has members: `ns`, `name`, `schema_id`, `attrs` |
| `requires` | list of tables | empty | What the group needs, as in a `[[requirement]]` |
| `topology_policy` | table | none | **Has no effect.** How its members should stand in different places: `spread_depth`, `spread_min_distinct` (`1`), `prefer_shared_depth` (`0`), `enforcement` (`"Soft"` or `"Hard"`). What is enforced is `topology_policies` in the [configuration of the node](configuration.md) ([locality](../features/locality.md)) |

```toml
# examples/units/elastic_intent/coop-operator.toml
[[group]]
name = "rush-pool"
  [group.filter]
  ns   = "rush"
  name = "worker"
```

If a live [intent](../features/governed-membership.md) decides who is in the group, the gateway refuses to define it anew: 403 `governed_group`.

## `[[lane]]`

A stage in a [tuple space](../features/tuple-space.md) that the unit puts work into, or takes work from.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `name` | text | required | The stage |
| `role` | text | required | `"produces"` or `"consumes"` |

```toml
# examples/units/llm_council/perish.toml
[[lane]]
name = "spec.perish"
role = "consumes"
```

## `[[mandate]]`

What the unit expects to be allowed. What is not named is not allowed.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `holder` | text | required | Who holds it |
| `scope` | text | required | Over what |
| `operations` | list | required | Each one, as `{operation}:{resource}`. There is no sign for "all" |
| `established_by`, `purpose` | text | none | Who gave it and why. For people to read: nobody checks it |

```toml
# tests/fixtures/units/depot-remit/client.toml
[[mandate]]
holder     = "client"
scope      = "depot-remit"
operations = ["skill.invoke:skill:depot/dispatch", "skill.invoke:skill:ledger/export"]
```

## `[[rule]]`

What is allowed. What no rule allows is refused. **The first rule that fits decides**, so put the narrow ones before the wide ones.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `actor` | text | required | Who, or `"*"` for anybody |
| `operation` | text | required | What, such as `"skill.invoke"`, or `"*"` |
| `resource` | text | required | On what, such as `"skill:depot/dispatch"`, or `"*"` |
| `requires_scopes` | list | empty | Rights that the caller's token must have |
| `requires_mandate` | text | none | The caller must hold a live [mandate](../features/mandates.md) over this scope |
| `requires_grant` | true or false | `false` | Somebody must [allow this one call](../features/grants.md). Not together with `requires_mandate` |
| `requires_values` | table | empty | Arguments of the call that must have exactly these values |
| `requires_facts` | list | empty | Things that the built-in evaluator cannot know, such as a budget. Then it answers *indeterminate*, and nothing runs |
| `cancellable` | true or false | `false` | The call must be one that can be cancelled. Where it cannot, the provider refuses it |
| `signed_with` | list | empty | For a decision on a grant: how it must be signed. See below |
| `exposure` | table | none | Makes it a rule that holds calls back. See below |

```toml
# tests/fixtures/units/depot-remit/gateway.toml
[[rule]]
actor            = "client"
operation        = "skill.invoke"
resource         = "skill:depot/dispatch"
requires_mandate = "depot-remit"
```

**A call to an installed component** is decided at the node that has it. There the caller is the node that calls, `"node:<ip>:<port>"`, and not the unit. So `actor` is that name or `"*"`. The operation is `"tools/call"` on `"tool:<name>"` for a component
`tool/<name>`, and `"cap.invoke"` on `"cap:<ns>/<name>"` for any other. `wire-check` reports `node-decided edge` if the rule names a unit instead ([provider enforcement](../features/provider-enforcement.md)).

**With `requires_grant`**, other rules must say who may give the grant and take it back. Without them, `wire-check` warns: `unissuable grant`. The grant is held by the node of the agent.

```toml
# templates/governed-call-py/units/purchaser.toml — a tool that waits for a grant, and who may issue and revoke one
[[rule]]
actor          = "purchaser"
operation      = "tools/call"
resource       = "tool:purchase.approve"
requires_grant = true

[[rule]]
actor     = "token:governed-call/treasurer"
operation = "grant.issue"
resource  = "tool:purchase.approve"

[[rule]]
actor     = "token:governed-call/treasurer"
operation = "grant.revoke"
resource  = "tool:purchase.approve"
```

**`signed_with`** is for rules on `grant.issue`, `grant.refuse` and `grant.revoke`. It lists the ways of signing that you accept: `service`, `os_presence(macos, unbound)`, `tty`, `recording`. None of them is above another, so name each one you want. A decision
without a signature then counts for nothing. What `os_presence` and the others say about a person's key is what the operator was told when issuing the certificate, and no node can check it ([consent certificates](../features/consent-certificates.md)).

**`exposure`** allows nothing. It holds a call back when too much that came before it has no known outcome yet ([exposure policy](../features/exposure-policy.md)):

| Field | Type | Default | Meaning |
|---|---|---|---|
| `max_unresolved` | number | none | Hold from this many on |
| `max_oldest_age_ms` | number | none | Hold when the oldest is older than this. Give one of the two, or both |
| `scope` | text | `"enforcement_point"` | What is counted: what this gateway has seen, or the whole fleet with `"fleet_tally"` |

```toml
# an exposure rule: hold the planner's next call when three effects before it have no known outcome, or one has had
# none for ten minutes, counted over the whole fleet
[[rule]]
actor     = "planner"
operation = "tools/call"
resource  = "*"
exposure  = { max_unresolved = 3, max_oldest_age_ms = 600000, scope = "fleet_tally" }
```

Such a rule has no `requires_…`, no `cancellable` and no `signed_with`.

## `[hosts]`

This machine installs components and files. For what each setting protects, see [install only code that you trust](../secure/installing-code-safely.md).

| Field | Type | Default | Meaning |
|---|---|---|---|
| `kinds` | list | empty | What it can run: `"wasm-component"`, `"blob"` (a file). With none it installs nothing, and the stem warns |
| `trusted_publishers` | list | empty | Whose signatures count: the keys, `pair:` and 64 hex digits, as `mycelium-artifact keygen` prints them. **With none, the file is refused** |
| `publisher_namespaces` | table | empty | What each of these keys may provide: `"pair:…" = ["text", "tool/echo"]`, a namespace or a single name. **A key that is not named here provides nothing** |
| `accept_unsigned` | true or false | `false` | Install what nobody has signed. Then `trusted_publishers` must be empty. Never do this where others can publish |
| `trusted_reviewers` | list | empty | Whose word makes a proposed component a real one. With none, [a proposal](../features/shadow-acceptance.md) is never installed for real here |
| `operator_publishers` | list | empty | Those of the trusted keys that are your own. They are not under `fuel_per_call` |
| `install_budget_bytes` | number | none | The most it installs, in bytes |
| `headroom` | number | `0.8` | How much of what the machine has free an install may use, above 0 and up to 1 |
| `placement_root` | text | `artifacts` | Where files are put. Stems can share it |
| `memory_limit_bytes` | number | 256 MiB | Memory for one component, up to 4 GiB. A component can ask for less. One that asks for more is not installed. One that says nothing is not counted in `headroom`, and may still use all of this |
| `call_deadline_ms` | number | `5000` | How long one call into a component may take. Then it is stopped. For all publishers |
| `fuel_per_call` | number | none | How many instructions one call may use. For all but your own keys |
| `operator_fuel_per_call` | number | none | The same for your own keys |
| `install_deadline_secs` | number | `3600` | How long an install may take, from fetching to starting |

No limit of time, memory or instructions can be 0. All of this section is read at the start.

- If two trusted keys may provide the same name, a new install takes the key that stands first in `trusted_publishers`. What is already installed stays.
- **A component can send signals only under its own name:** one that provides `{ns}/{name}` sends kinds under `comp/{ns}/`, and never one of the protected kinds of calls. What it must not send is dropped, logged, and counted in `mycelium_wasm_host_emits_refused_total`. No field here changes that.

```toml
# examples/units/model_deploy/model-host.toml
[hosts]
kinds                = ["blob"]
install_budget_bytes = 8589934592
headroom             = 0.8
trusted_publishers   = ["pair:1a1a43fa0d63270c4b5acfc76d2ccf3ac3aced1724e541ad85b78c4543e5b449"]
placement_root       = "/var/lib/mycelium/artifacts"
```

The key in this example belongs to our examples, and its private half is public. Use your own.

## `[[presence]]`

Always have this many providers, whether somebody asks or not. It needs `[hosts]`.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `ns`, `name`, `schema_id`, `attrs`, `ranking` | as in a `[[requirement]]` | | Of what |
| `min_providers` | number | required | At least so many, from 1 on |
| `max_providers` | number | none | At most so many |

```toml
# examples/units/catalog/late.toml
[[presence]]
ns            = "route"
name          = "optimize"
min_providers = 2
```

- **Only the stems with this section take care of it.** It is not told to the others. So write it into the file of each that should help.
- **It is a goal.** For a while there can be too few or too many.
- **Above `max_providers`, all stems work out in the same way who stops.** Providers that are not stems, or do not have the section, are never asked to stop, so they count first.
- **Do not let two sections overlap**, such as one for all regions and one for a single region, each with a tight limit. They can pass a provider to and fro. [More on presence](../features/presence-bands.md).

## `[[schedule]]`

Work that comes back at fixed times. One node of several does it each time ([recurring work](../features/recurring-work.md)).

| Field | Type | Default | Meaning |
|---|---|---|---|
| `id` | text | required | Its name in the whole fleet: letters, digits, `.`, `_` and `-`, not with a `.` first, no `..`, and not ending in `.holder` |
| `period_secs` | number | required | How often, 1 to 604800, which is a week. There is no calendar |
| `phase_secs` | number | `0` | How much later than the full period. Less than `period_secs` |
| `on_missed` | text | `"skip"` | What to do about times at which nobody ran: `"skip"` them, `"run_late"` each of them, at most 64, or `"run_once"` for all |
| `holders` | table | required | Who may do it: a filter as in a `[[requirement]]`, without `ranking` |

```toml
[[schedule]]
id          = "ledger-close"
period_secs = 3600
phase_secs  = 300
on_missed   = "run_once"
  [schedule.holders]
  ns   = "ledger"
  name = "closer"
```

- **Times count from 1970.** `3600` with a phase of `300` is five past each full hour.
- **Each time has its own id**, `sched/{id}/{number}`. Give it to the place where the work takes effect. If the network is split, two nodes can run the same time, and that id is how the destination notices.
- **A run has one period to finish.** After that it is given up.
- **To change the period or the phase, use a new `id`,** and remove the old one when the new one runs. If nodes disagree on them, nobody runs.
- **`wire-check` reports** `schedule without holders` if no unit that runs it has such a capability, and `schedule declared two ways`.

## `[[activation]]`

What to run after a file was installed, such as loading a model. It needs `"blob"` in `[hosts].kinds`. There can be one for each `ns` and `name`.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `ns`, `name` | text | required | What the file provides |
| `command` | list | required | The program and its arguments. There is no shell, unless you name one |
| `probe` | list | empty | The program that says if it works: exit code 0 is yes. Without one, it is enough that the file is there. It has 30 seconds |
| `timeout_secs` | number | `300` | How long `command` may take |
| `resolve_artifact_refs` | true or false | `false` | Make a copy of the file in which each `artifact:<64 hex digits>` is the path where that file was put. If one is not there yet, the next round tries again |

Nothing is offered before the probe says yes. After that it is asked about every ten seconds. When it says no, the file is taken out, and the next round installs it again.

In `command` and `probe` you can write:

| | Becomes |
|---|---|
| `{path}` | the file |
| `{dir}` | the directory that all installed files of this stem are in |
| `{artifact}` | its checksum |
| `{ns}`, `{name}` | what it provides |
| `{rendered}` | the copy that `resolve_artifact_refs` makes |

```toml
# examples/units/model_deploy/model-host.toml
[[activation]]
ns   = "llm"
name = "storyteller"
resolve_artifact_refs = true
command      = ["sh", "/repo/examples/units/model_deploy/ollama-activate.sh", "{rendered}", "coop-storyteller"]
probe        = ["sh", "/repo/examples/units/model_deploy/ollama-probe.sh", "coop-storyteller"]
timeout_secs = 300
```

**Without the next section, the command may do all that the stem may do.** It is your command, from a file that somebody has read. The sandbox is for components, and not for this. In each case, run the stem as a user with few rights.

### `[activation.confine]`

Limits what the command and its probe can reach. **If this machine cannot do that, nothing runs.** An empty section is the strictest ([what work can reach](../secure/confinement-and-egress.md)).

| Field | Type | Default | Meaning |
|---|---|---|---|
| `read` | list | empty | Paths that it may read, besides the system's programs and the installed files |
| `write` | list | empty | Paths that it may read and write |
| `connect` | list | empty | Where it may connect to: `localhost:<port>` or `*:<port>`. With none there is no network |
| `egress` | table | none | Reach hosts by name: [the next section](#activationconfineegress) |
| `env` | list | empty | Variables of the stem that it may see. Besides these it sees `PATH`, `HOME`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ` and `TMPDIR`, with `egress` also the address of the proxy, and nothing else. A variable that holds a secret of the node, `NO_PROXY`, or one of the proxy's own is refused |
| `backend` | text | `"auto"` | `"seatbelt"` (macOS) or `"landlock"` (Linux), if you want to insist |

```toml
# A model runtime on macOS: read the placed weights, reach the local Ollama server, nothing else.
[[activation]]
ns   = "llm"
name = "storyteller"
resolve_artifact_refs = true
command = ["/Applications/Ollama.app/Contents/Resources/ollama", "create", "coop-storyteller", "-f", "{rendered}"]
probe   = ["/Applications/Ollama.app/Contents/Resources/ollama", "show", "coop-storyteller"]
  [activation.confine]
  read    = ["/Applications/Ollama.app"]
  connect = ["localhost:11434"]
```

**Paths.** A path is absolute, or begins with `{dir}` or `{path}`. It has no `..`, and it must be there when the command runs.

- `write = ["{dir}"]` lets the command change **every** installed file. Make a directory of its own for it.
- Links: one that leads into a directory that the command can write, or that lies in one, is refused, since the command could have made it.
- To replace a file or a directory while the stem runs, rename the new one over the old, in one step. If the stem looks while nothing is there, it takes the install out and does it again.
- On Linux, a link is also refused on a disk that is mounted in more than one place and that holds a path for writing. In a container that is often so, because `/etc/hosts` and others come from the host's disk. Name the path itself, without a link.
- Do not reach a path for writing through another file system, such as `bindfs`, `overlayfs` or a network share of the same machine. That is not noticed.

**What each system does:**

| | macOS, Seatbelt | Linux, Landlock with seccomp |
|---|---|---|
| Needs | `sandbox-exec` | Linux 6.2, with `connect` 6.7, on x86_64 or aarch64 |
| Can always read | the system's programs and libraries, and from `/private/etc` the names of hosts and users, the time zone and the public certificates | the same, from `/etc` |
| Cannot read, unless named | everything else. So also not `/usr/local`, `/opt/homebrew`, `/Applications`, the keys of the node, or its configuration | the same |
| Can always write | `/dev/null` | `/dev/null` |
| `localhost:<port>` | only this port on this machine | **refused.** Linux limits the port and not the address. Write `*:<port>` |
| `*:<port>` | this port everywhere, and looking up names | this port everywhere. Names are found only in `/etc/hosts` |
| Listening, UDP and others | no | no |

The full lists of paths are in [`activation_sandbox.rs`](../../mycelium-wasm-host/src/activation_sandbox.rs).

**Not limited:** processor time and memory, and seeing that a file exists, how large it is and when it was changed. On Linux before Landlock 6, the command can also send signals to other processes of the same user.

**What you see of it:** the stem logs at its start for each command whether it is confined. The [report of the node](../features/guarantee-report.md) has it as `stem.activation_confined`. A refusal is in the file of decisions under `prov.activation` or `prov.probe`:

| Reason | Means |
|---|---|
| `confinement_unavailable` | this machine cannot do it |
| `confinement_failed` | it can, but not this time: often a path is missing, or is a link that is refused |
| `confinement_changed` | the paths changed while the probe ran, twice |
| `egress_proxy_unavailable` | the proxy of the next section did not start |

### `[activation.confine.egress]`

The command can reach hosts by their name, and use a secret that it never sees. For that the stem runs a small proxy on this machine, one for each such command.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `hosts` | list | empty | `https://host[:port]` or `http://host[:port]`, without a path and without `*`. The node's own [`egress`](configuration.md#egress) must allow them too, or the stem does not start |
| `credentials` | list | empty | Names of [secrets](configuration.md#egress_credentials) that the node has and that this command may use |

```toml
# A model card fetch: reach one API by name, with the node's key attached at the proxy.
[hosts]
kinds              = ["blob"]
trusted_publishers = ["pair:1a1a43fa0d63270c4b5acfc76d2ccf3ac3aced1724e541ad85b78c4543e5b449"]
publisher_namespaces = { "pair:1a1a43fa0d63270c4b5acfc76d2ccf3ac3aced1724e541ad85b78c4543e5b449" = ["llm/tuned"] }
placement_root     = "/var/lib/mycelium/artifacts"

[[activation]]
ns   = "llm"
name = "tuned"
# http:// to the proxy: the proxy originates TLS to the https:// entry and attaches the key.
command = ["/usr/bin/curl", "-sf", "-o", "/var/lib/mycelium/out/card.json",
           "-H", "Authorization: Bearer mycelium-credential:example-api",
           "http://api.example.com/v1/models/{name}"]
  [activation.confine]
  write = ["/var/lib/mycelium/out"]   # must exist when the activation runs
  [activation.confine.egress]
  hosts       = ["https://api.example.com"]
  credentials = ["example-api"]       # the node's [[egress_credentials]] name = "example-api", host = "api.example.com"
```

This file is complete. The node needs the secret `example-api`, and the directory must exist.

**How the command uses it.** It finds the proxy in `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY`, as most programs do.

| The command asks for | What happens | A secret? |
|---|---|---|
| `http://api.example.com/…` | the proxy sends it on, over `https` if the list says so | **yes:** write `mycelium-credential:<name>` in a header, where the secret would stand |
| `https://api.example.com/…` | the proxy only passes it through | no: it cannot see inside. A host for which the command has a secret is refused this way |

So **with a secret, write `http://`.** That part of the way stays on this machine.

- The secret goes only to the host and path it is meant for. In what comes back, it is replaced by `*`, also if the host repeats it. A host that answers in compressed form although it was asked not to gets a 502.
- A redirect goes through the proxy again, and has to be on the list too.
- A refusal is a 403 with the header `x-mycelium-egress: refused`, and the body says why. 407 means that the token of the proxy is missing, 400 that the request has another form than a proxy takes, and 503 that the proxy is full.

**To change `hosts` without a restart,** replace the file by renaming a new one over it, and send the stem a `SIGHUP`. The next request meets the new list, and a connection that is already open stays. If the new file is wrong, the old list stays. If the
section is gone from the file, the list is empty, and nothing is let through. `credentials`, `env` and a section that is new need a restart. In a program it is `Stem::set_activation_egress_hosts`.

**Who can use the proxy:** only processes of the same user that have its token.

| Limit | |
|---|---|
| requests at once | 64. One more gets a 503 |
| bodies at once, and the size of each | 4, 16 MiB |
| to send the headers of a request | 10 s |
| an open `https` connection with nothing in it | closed after 5 minutes, and after 2 s when the command has finished sending |
| connections, over all proxies of the stem | a quarter of the open files that the process may have. If a proxy would get fewer than 8, the command is refused |

**What it does not do:**

- **On Linux, the command can also reach other machines on the port of the proxy,** since only the port is limited there. So `stem.activation_egress` is not reported as enforced on Linux. It also is not if the command has a `connect` of its own.
- Hosts are compared by name. Where the name leads is not checked.
- A secret in the address or the body is not filled in. One that the host sends back in another form, such as a hash, is not recognised.
- Another process of the same user can crowd the command out.
- There is no HTTP/2 between the command and the proxy, and no proxy for a command that is not confined.
- On macOS, another user who opens very many connections can make the proxy refuse all, until there are fewer. It never lets one through by that.

## `[[serve]]`

Offer a model that runs beside this stem, for as long as its file is installed here. When the file goes, so does the offer, and a [router](../features/reason-router.md) takes another node. The stem needs the feature `llm`, which the published one has.

| Field | Type | Default | Meaning |
|---|---|---|---|
| `ns` | text | `"llm"` | With `name`, what the model is called in the fleet |
| `name` | text | required | |
| `endpoint` | text | required | Where the model answers, in the form of OpenAI, such as `http://localhost:11434/v1` |
| `model` | text | required | What it is called there |
| `while_live` | table | none | `ns` and `name` of the install it depends on. It must have another name than the model itself, such as `storyteller-deploy`. Without it, the model is always offered |
| `credential` | text | none | The name of a [secret](configuration.md#egress_credentials) of the node. The stem never sees the secret itself |
| `api_key_env` | text | none | The name of a variable that has the key. If it is not set, the stem does not start |
| `api_key` | text | `"none"` | The key itself. Only for a file that nobody else gets |
| `max_tokens` | number | `256` | How long an answer may be |
| `temperature` | number | `0.7` | |

Use one of `credential`, `api_key_env` and `api_key`.

```toml
# examples/units/reheal_deploy/survivor.toml
[[serve]]
name       = "storyteller"
endpoint   = "http://172.40.0.56:11434/v1"
model      = "coop-storyteller"
max_tokens = 48
# api_key_env = "COOP_INFERENCE_KEY"   # a keyed endpoint names its variable; a local Ollama needs none
[serve.while_live]
ns   = "llm"
name = "storyteller-deploy"
```

- **Call it** with `POST /gateway/llm/call`, or through the router, under `/gateway/reason/`. It is not offered over A2A.
- **Two sections with one name** are allowed if they depend on different installs and are the same otherwise. If not, the stem does not start.

## Components that are tools

There is no section for this. A component whose description says `ns = "tool"` is an [MCP tool](../features/mcp-tools.md) at the node that has it, and stops being one when it is taken out.

If the component answers the call `describe` with `{"description": …, "inputSchema": …}`, models see that. Otherwise they see a form that takes anything. Only a real failure of the component is an error. Whatever text it gives back is its result.
