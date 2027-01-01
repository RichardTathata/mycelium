---
source: examples/first_fleet
scene: docs/examples/scenes/first-fleet.scene.jsonl
chapter: 1
spine: 1
themes: [develop, operate, secure]
capabilities: [ST2, ST3, ST4, ST5, GC1, GC3, GC4, GC5]
patterns: [P12, P13]
ci: "✓"
---

# A fleet that grows, in fifteen minutes

## In brief

The Riverside Seed Library has a front desk and two spare machines. Somebody at the desk wants to know where the tomato
seeds are, and nothing in the library can say. One spare machine sees that the question has no answer, fetches the small
program that answers it, checks who signed it, and starts it. When that machine stops, the other one takes over.

You do this yourself, with the published programs and no compiler. In this example you will:

- install the three programs and write a project;
- see an unsigned component refused, check it, and sign it with a key you make;
- ask for something nobody offers, and watch the fleet grow it;
- stop the machine that answers, and get the same answer from the other.

<div class="flow-player" id="fleet-flow"
     data-flow-renderer="generic"
     data-flow-scene="examples/scenes/first-fleet.scene.jsonl"
     data-flow-label="A seed library grows the lookup it lacks">
<p>On the documentation site, an animated diagram plays here. The diagram below shows the same steps.</p>
</div>

```mermaid
flowchart LR
  accTitle: A seed library grows the lookup it lacks
  accDescr: A spare machine refuses an unsigned component. Signed by a key it trusts, it is installed because the desk asks for it and nobody offers it. When that machine stops, the second installs it and answers.
  c_you["you"]
  c_cat[("catalogue")]
  c_desk(("desk"))
  c_a(("stem-a"))
  c_b(("stem-b"))
  c_cat --x|"① unsigned (refused: not_signed_by_trusted_publisher)"| c_a
  c_you -->|"② check, sign"| c_cat
  c_desk -->|"③ ask"| c_a
  c_cat -->|"④ install"| c_a
  c_a -->|"⑤ call: gossip"| c_desk
  c_desk -->|"⑤ call: call"| c_a
  c_a -->|"⑤ call: answer"| c_desk
  c_cat -->|"⑥ take over: install"| c_b
  c_b -->|"⑥ take over: gossip"| c_desk
  c_desk -->|"⑥ take over: call"| c_b
  c_b -->|"⑥ take over: answer"| c_desk
```

## Run it

You need Linux or a Mac with Apple silicon, `curl`, and about fifteen minutes. Everything runs on your machine, on the
ports 7960 to 7962 and 8360. Use one terminal from start to end: later commands use what earlier ones set.

This works with the release 3.0.0 and later ones: earlier ones do not carry the sample component.

Download the three programs and the sample component, and check them. On a Mac, set `P=macos-aarch64`; on a Linux machine
with an ARM processor, `P=linux-aarch64`. An older Mac has no `sha256sum`: write `shasum -a 256` in its place, here and further down.

```bash
R=https://github.com/RichardTathata/mycelium/releases/latest/download
P=linux-x86_64
curl -fsSLO $R/SHA256SUMS
T=$(grep -o "mycelium-[^ ]*-$P.tar.gz" SHA256SUMS)
curl -fsSLO $R/$T
curl -fsSLO $R/seeds-lookup.wasm
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf $T
export PATH=$PWD/${T%.tar.gz}:$PATH
```

Write the project, and ask what the desk would start with. `doctor` starts nothing. It lists what this configuration
protects and what it leaves open; `profile = "dev"` leaves much open, which is fine on one machine.

```bash
mycelium init my-library --template seed-library
cd my-library
mycelium doctor desk.toml > doctor.txt
```

Make a key to sign with, and name it as the one key the spare machines trust. Then ask what they would say to the
component as it came:

```bash
mycelium-artifact keygen --out publisher.key > publisher.txt
KEY=$(grep -o 'pair:[0-9a-f]*' publisher.txt | head -n 1)
sed -i.bak "s/pair:YOUR-KEY/$KEY/g" units/stem.toml
mycelium-artifact verify library --unit units/stem.toml || true
```

**You should see** it refused. Nobody has signed the line in the catalogue, and the component is not in the library yet:

<!-- output: examples/first_fleet/ci_smoke.sh::the_page -->
```text
problem: line 1 (tool/seeds-lookup, …): provenance does not verify against any trusted publisher
problem: line 1 (tool/seeds-lookup, …): bytes are not in the library
verified 1 manifest line(s): 2 problem(s)
```

Your signature says that you vouch for this component. So look before you sign: the sum of the file must be the one the
release published, and [its source](../../mycelium-wasm-host/tests/fixtures/seeds-lookup-component/src/lib.rs) is less
than a hundred lines, with the reading of its argument. The same folder has the lock file with the libraries it is built from. The component asks for nothing of
Mycelium's: it reads no state and sends no signal. Then sign it, and ask again:

```bash
cp ../seeds-lookup.wasm .
grep seeds-lookup.wasm ../SHA256SUMS | sha256sum -c -
mycelium-artifact publish seeds-lookup.toml --library library --key publisher.key
mycelium-artifact verify library --unit units/stem.toml
```

<!-- output: examples/first_fleet/ci_smoke.sh::the_page -->
```text
seeds-lookup.wasm: OK
published tool/seeds-lookup as … (… B, wasm-component) signed by pair:…, good until …
note: whom an acceptance is for is not checked …
verified 1 manifest line(s): ok
```

The note is about a second signature, which a fleet may also ask for. This one does not.

Start the desk, and let it say what it needs. Nobody can answer yet:

```bash
mycelium -c desk.toml > desk.log 2>&1 &
sleep 5
curl -s http://127.0.0.1:8360/gateway/units/declare -H 'Content-Type: application/json' -d @ask.json > declared.json
sh ask.sh tomato
```

<!-- output: examples/first_fleet/ci_smoke.sh::the_page -->
```text
nobody answers for seeds-lookup
```

Start the first spare machine. You give it no order; ask again, for up to a minute:

```bash
mycelium-stem -c stem-a.toml --units units/stem.toml --library library --librarian library/manifest --publisher $KEY > stem-a.log 2>&1 &
A=$!
sh ask.sh tomato 60
```

<!-- output: examples/first_fleet/ci_smoke.sh::the_page -->
```text
127.0.0.1:7961 answers: tomato: shelf 3, sow indoors from March
```

Start the second one. It has nothing to do, as somebody answers already. Then stop the first, and ask again:

```bash
mycelium-stem -c stem-b.toml --units units/stem.toml --library library --librarian library/manifest --publisher $KEY > stem-b.log 2>&1 &
sleep 10
kill $A
sh ask.sh leek 60
```

<!-- output: examples/first_fleet/ci_smoke.sh::the_page -->
```text
127.0.0.1:7962 answers: leek: shelf 1, sow from March
```

Stop what still runs:

```bash
kill $(jobs -p)
```

## What this run shows, and what it does not

**What it asserts.** An unsigned component is refused by the trust list of the machine that would run it. A component that a
trusted key signed is installed because a capability is asked for and missing, on a machine nobody chose. When that
machine leaves, the next one does the same.

**What is a stand-in.** All three nodes run on one machine, so nothing crosses a network. The component knows four seeds
by heart. You are publisher and operator in one; in a fleet these are two people, and the key never leaves the first.

**What was in force.** The trust list, and the binding of your key to the one name `tool/seeds-lookup`. `profile = "dev"` adds
no certificates, and any program on this machine can use the desk's gateway.

**What it does not exercise.**

- **Limitation:** a crash. The first machine is asked to stop and says goodbye. After a crash its offer stays visible until
  it runs out, and answers are missing for that time
  ([presence bands](../features/presence-bands.md)).
- **Limitation:** two machines that see the question at once. Here the second starts later. Both may then install, and that
  costs room, not correctness ([a stem fleet](first-stem-fleet.md) shows a floor and a ceiling).
- **Limitation:** a production fleet. Certificates, tokens and a record of decisions come later in the journey
  ([what is proven](../operations/what-is-proven.md)).

## Walkthrough

### ① The component is unsigned, and refused

<a class="flow-step" id="step-1" href="#fleet-flow" data-flow-step="1">▶ Show this step</a>

The spare machines read one file. It says what kind of thing they run, whose signature they trust, and what that key may
provide:

<!-- snippet: templates/seed-library/units/stem.toml#all -->
```toml title="units/stem.toml"
# What a spare machine may run, and whose work it trusts. Both stems read this one file.
principal = "stem"

[hosts]
kinds = ["wasm-component"]
# The only key whose lines these machines install, and the only name it may provide. Put your own here.
trusted_publishers = ["pair:YOUR-KEY"]
publisher_namespaces = { "pair:YOUR-KEY" = ["tool/seeds-lookup"] }
```

1. `trusted_publishers` is the whole trust: a line in the catalogue that no such key signed is not installed.
2. `publisher_namespaces` is the second limit. Your key may provide `tool/seeds-lookup` here and nothing else.

`verify --unit` asks the same questions as the machine would, without starting it.

### ② You check it, and sign it

<a class="flow-step" id="step-2" href="#fleet-flow" data-flow-step="2">▶ Show this step</a>

The release publishes the component without a signature, and its SHA-256 sum beside it. `publish` reads the description,
stores the component under that same sum, and signs the line: this capability, these bytes, this size, until this date.

<!-- snippet: templates/seed-library/seeds-lookup.toml#all -->
```toml title="seeds-lookup.toml"
# The component, described for the catalogue: what it provides once installed, and what a machine must have room for.
kind             = "wasm-component"
bytes            = "seeds-lookup.wasm"
est_install_secs = 1

[provides]
ns   = "tool"           # a capability in `tool` is an MCP tool: any MCP client can list it and call it
name = "seeds-lookup"

[requires]
disk_bytes = 0
mem_bytes  = 67108864
```

### ③ The desk asks, and nobody answers

<a class="flow-step" id="step-3" href="#fleet-flow" data-flow-step="3">▶ Show this step</a>

The desk declares a requirement through its own gateway. The requirement is a small record that every node hears of.

<!-- snippet: templates/seed-library/ask.json#all -->
```json title="ask.json"
{"toml": "principal = \"desk\"\n\n[[requirement]]\nns = \"tool\"\nname = \"seeds-lookup\"\n", "interval_secs": 5}
```

### ④ A spare machine installs it

<a class="flow-step" id="step-4" href="#fleet-flow" data-flow-step="4">▶ Show this step</a>

`mycelium-stem` is a node that can host. It compares what is required with what is offered, finds `tool/seeds-lookup` missing,
and finds a signed line for it in the catalogue. It checks the signature and the sum, starts the component in a sandbox,
and then offers it to the fleet as an MCP tool. `grep provisioned stem-a.log` shows the moment.

### ⑤ The desk finds it by name, and calls it

<a class="flow-step" id="step-5" href="#fleet-flow" data-flow-step="5">▶ Show this step</a>

`ask.sh` knows no machine. It asks the desk who offers `tool/seeds-lookup`, and prints that name with the answer. The call is
an ordinary MCP `tools/call` to the desk, which passes it to the machine that has the tool:

<!-- snippet: templates/seed-library/ask.sh#all -->
```sh title="ask.sh"
# sh ask.sh SEED [SECONDS]: ask the desk who offers the tool seeds-lookup, and call the tool through the desk. With SECONDS,
# try again until somebody answers, and fail if nobody has when the time is over.
set -eu
desk=http://127.0.0.1:8360
left=${2:-0}
while :; do
  node=$(curl -s "$desk/gateway/capability/resolve?ns=tool&name=seeds-lookup" | tr ',' '\n' | grep -o '"node_id":"[^"]*"' | head -n 1 | cut -d '"' -f 4) || true
  if [ -n "$node" ]; then
    answer=$(curl -s "$desk/mcp" -H 'Content-Type: application/json' \
      -d "{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"tools/call\", \"params\": {\"name\": \"seeds-lookup\", \"arguments\": {\"seed\": \"$1\"}}}") || true
    text=$(printf '%s\n' "$answer" | sed -n 's/.*"text":"\\"\([^"\\]*\)\\"".*/\1/p')
    if [ -n "$text" ]; then
      echo "$node answers: $text"
      exit 0
    fi
  fi
  if [ "$left" -le 0 ]; then
    echo "nobody answers for seeds-lookup${node:+ ($node: $answer)}"
    [ -z "${2:-}" ]; exit
  fi
  left=$((left - 1))
  sleep 1
done
```

### ⑥ The first machine stops, and the second takes over

<a class="flow-step" id="step-6" href="#fleet-flow" data-flow-step="6">▶ Show this step</a>

A machine that stops in good order takes its offer back. The requirement is unmet again, and the second machine does what
the first one did: same file, same catalogue, same checks.

## What to try next

- Change one letter of `seeds-lookup.wasm` in `library/` and run `verify` again.
- Take your key out of `trusted_publishers` in `units/stem.toml`, and start a stem.
- Next in the journey: [the example that shares a state](../journey/README.md). To see a floor of two machines held,
  read [a stem fleet](first-stem-fleet.md).
- For a coding agent: `mycelium skills get fleet` prints the guide it should read first.

## Where this matters

Use this where machines should fill the gap themselves: small sites without an operator at hand, or a fleet in which the
set of tools changes more often than the machines. Where one person decides which program runs on which machine, a plain
deployment is simpler ([provisioning on demand](../features/demand-provisioning.md)). Go on with
[developing](../develop/README.md) to write a component or an agent of your own, with
[operating](../operate/README.md) to run such a fleet, or with [security](../secure/README.md) for
[whose code may be installed](../secure/installing-code-safely.md).

## Tested by

`examples/first_fleet/ci_smoke.sh` runs the commands of this page, as they stand here, on every change, with programs built
from that change. `first-fleet.yml` runs the whole page, the download too, against each published release, and fails after
fifteen minutes.
