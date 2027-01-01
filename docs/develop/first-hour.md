---
theme: develop
---

# The first hour, without a toolchain

```mermaid
flowchart LR
  accTitle: Six steps from a download to a report
  accDescr: Download the program and check it. Write a small project. Let one caller write a value and see another one refused. Ask for approval and restart in the middle. Lose an answer and see the work done only once. Read what your node enforces.
  A["① download<br/>and check"] --> B["② a small<br/>project"] --> C["③ one call goes through,<br/>one is refused"]
  C --> D["④ an approval<br/>survives a restart"] --> E["⑤ a lost answer,<br/>one effect"] --> F["⑥ what does<br/>my node enforce?"]
```

## What it is

Six steps with the published program and Python. You need no Rust, no model and no API key. At the end you have a node that
refuses a caller, an approval that holds, and a report of what is protected and what is not.

## Why it matters

Somebody in Riverside has one free hour and wants to know whether this is worth a second one. They should see it refuse
something, and not only see it run.

## When to use it, and when not

- **Use it** to get to know the published program, or a machine you will run it on.
- **Not** as a pattern for production: one node, a password in a file, no certificates of your own. See
  [before you go live](../operations/production-readiness.md).
- **If you write Rust,** start with [installation](../guide/installation.md).

## How

### Before you start

You need `bash`, `curl`, and Python 3.10 or newer with `pip`. On Linux also `libssl3` and `ca-certificates`. The ports 7950 and
8300 must be free.

```sh
TAG=v2.46.0                       # the release you want
REPO=RichardTathata/mycelium
PLATFORM=linux-x86_64             # or linux-aarch64, macos-aarch64
```

The commands below are written for a clean Linux machine where you are root. Elsewhere, change this:

| You have | Do |
|---|---|
| macOS without `sha256sum` | `shasum -a 256 --ignore-missing -c SHA256SUMS` |
| no root rights | `mkdir -p ~/.local/bin && export PATH="$HOME/.local/bin:$PATH"`, and install to `~/.local/bin/mycelium` |
| a Python that refuses `pip install` | `python3 -m venv ~/.venv-mycelium && . ~/.venv-mycelium/bin/activate`, and keep it active for steps 2 to 6 |

### Step 1: download the program and check it

```bash one-hour:1
base="https://github.com/$REPO/releases/download/$TAG"
ver="${TAG#v}"
curl -fsSLO --retry 5 --retry-delay 5 --retry-all-errors "$base/mycelium-$ver-$PLATFORM.tar.gz"
curl -fsSLO --retry 5 --retry-delay 5 --retry-all-errors "$base/SHA256SUMS"
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf "mycelium-$ver-$PLATFORM.tar.gz"
install -m 0755 "mycelium-$ver-$PLATFORM/mycelium" /usr/local/bin/mycelium
got=$(mycelium --version)
[ "$got" = "mycelium $ver" ] || { echo "::error::mycelium --version printed [$got]"; exit 1; }
```

The sum shows that the file arrived whole. To check also who built it, see
[the published node](../guide/installation.md#the-published-node).

### Step 2: write a small project

```bash one-hour:2
mycelium init "$HOME/governed-call-py" --template governed-call-py
test -s "$HOME/governed-call-py/main.py" && test -s "$HOME/governed-call-py/node.toml"
pip install -q "https://github.com/$REPO/archive/refs/tags/$TAG.tar.gz#subdirectory=mycelium-py"
want=$(curl -fsSL "https://raw.githubusercontent.com/$REPO/$TAG/mycelium-py/pyproject.toml" | sed -n 's/^version *= *"\([^"]*\)".*/\1/p' | head -1)
got=$(pip show mycelium-py | sed -n 's/^Version: //p')
[ -n "$want" ] && [ "$got" = "$want" ] || { echo "::error::mycelium-py $got installed, the tag declares $want"; exit 1; }
echo "mycelium-py $got"
```

`mycelium init` writes a project of your own, with a node, a unit file and two callers in Python. The SDK comes from the same
release as the program.

### Step 3: one call goes through, and one is refused

```bash one-hour:3
cd "$HOME/governed-call-py"
MYCELIUM_BIN=mycelium python3 main.py | tee run.log
grep -q "alice declared \`purchaser\`" run.log
grep -q 'not enforced by this node' run.log
grep -q 'alice set demo/greeting: PERMITTED' run.log
grep -q 'reader set demo/greeting: REFUSED 403 — insufficient scope' run.log
grep -q 'the route needs kv:write' run.log
```

`alice` may write and does. `reader` may only read, and gets `403 insufficient_scope` with the right that is missing. This check
is the gateway's own. The rules in the unit file come back as `not_enforced`: this node has been told about them, and has not been
told to apply them.

### Step 4: an approval that survives a restart

The unit file has a tool that the purchaser may use only when the treasurer has approved it. `mycelium test --faults` builds a
small fleet from your files and tries it out. No answer means no. A stranger cannot approve. Then the node of the agent is stopped
before it has read the answer. After the restart the approval is still there, and nobody is asked twice.

```bash one-hour:4
cd "$HOME/governed-call-py"
{ cat node.toml; printf '\n[persistence]\nbase_path = "data/grant-persist"\n\n[tls]\nauto_cert_dir = "data/grant-tls"\n'; } > grant.toml
mycelium test --faults grant units --config grant.toml 2> grant.err | tee grant.log || true
grep -q '^grant: passed' grant.log || { tail -n 50 grant.err; exit 1; }
grep -q '✓ a grant-required tool is default-deny' grant.log
grep -q '✓ issuing is the declaration'"'"'s rule' grant.log
grep -q '✓ the grant holds across a restart' grant.log
```

The approval needs a signature and a disk, so the step adds `[tls]` and `[persistence]`. All this runs in the test's own fleet, in
a directory that is removed afterwards. The node of step 3 does not enforce it.

### Step 5: a lost answer, and one effect

Three nodes send work to a receiver that swallows one answer. The sender does not know whether the work was done. It asks the
receiver before it tries again, and so the work is done once.

```bash one-hour:5
cd "$HOME/governed-call-py"
{ cat node.toml; printf '\n[persistence]\nbase_path = "data/recovery-persist"\n'; } > recovery.toml
mycelium test --faults recovery units --config recovery.toml 2> recovery.err | tee recovery.log || true
grep -q '^recovery: passed' recovery.log || { tail -n 50 recovery.err; exit 1; }
grep -q '✓ the restarted node finds its lost-acknowledgement record unknown in its own ledger, probes before any retry, and the destination holds one effect' recovery.log
grep -q '✓ the destination saw each effect once' recovery.log
grep -q 'mycelium explain --closure' recovery.log
```

### Step 6: what does my node enforce?

```bash one-hour:6
cd "$HOME/governed-call-py"
mycelium doctor node.toml | tee doctor.log
grep -q 'start(): would start' doctor.log
grep -q 'guarantees: enforced' doctor.log
if grep -q 'gw.token_tables:' doctor.log; then echo '::error::gw.token_tables is listed as unmet'; exit 1; fi
```

`doctor` starts nothing. It reads your file and says whether a node would start with it, what it would enforce, and what not.

## Limitations

- **Limitation:** the node of step 3 checks who may use which route, and not your rules
  ([declared authority](../features/declared-authority.md) says how a node is told to apply them).
- **Limitation:** the receiver in step 5 is part of the test. Your own receiver must be able to recognise a repeat
  ([what is proven: a lost acknowledgement](../operations/what-is-proven.md#lost-acknowledgement-recovered-without-second-effect)).
- **Limitation:** we measure how long the commands take, in seconds, and not how long a person takes
  ([the job that runs them](../../.github/workflows/one-hour.yml)).

## Examples that show this

- [The project that step 2 writes](../../templates/governed-call-py/README.md), and
  [the same in Rust](../../templates/governed-call/README.md), where the rules of the unit file are applied.
- [The example index](../../examples/README.md) has more to run, with a toolchain.

## Reference

- [`init`](../features/init.md), [fault classes](../features/test-faults.md), [doctor](../features/doctor.md),
  [grants](../features/grants.md), [selective recovery](../features/selective-recovery.md).
- The commands of the six steps are those of a job that runs on each release, and
  [a test](../../tests/first_hour_tutorial.rs) compares them.
