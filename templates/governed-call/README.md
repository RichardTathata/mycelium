# governed-call

Two nodes, and one call that needs permission. Node A has a tool, and a rule that is checked **at A itself**, with no gateway in front. Node B calls it twice: once within what it may do, and once outside. The second call is refused,
and the tool does not run. Then B's prompt skill answers, from the text in `skills/demo/greeting.md`.

```sh
cargo run
```

You see `ledger=petty-cash: PERMITTED`, then `ledger=capital: REFUSED — "action_denied"` with the reason, the answer of the skill, and the records of both decisions, read from `data/evidence.log`.

## What is where

| Path | What it is |
|---|---|
| `src/policy.rs` | the rule. **Begin here** |
| `src/main.rs` | the program |
| `node.toml` | the configuration of node A. B takes the next port |
| `units/purchaser.toml` | what A offers, and who may call it |
| `skills/demo/greeting.md` | the text of the prompt skill. Change it, and run again |
| `data/` | written by a run: certificates, the decisions, the trace |

## Ask what happened

```sh
mycelium wire-check units/                         # do the declarations fit together?
mycelium doctor node.toml                          # what would this node enforce, and what not?
mycelium explain data/decisions.jsonl              # what did the nodes decide by themselves?
mycelium explain --correlation run-1 data/evidence.log   # what was decided about the calls?
mycelium test --faults units/ --config node.toml   # what happens if a key is withdrawn, or a node goes silent?
```

If a port is taken, change `bind_port` in `node.toml`.

## What this does not show

No person approves anything here, and no model runs: the skill repeats what it was given. Both nodes hold the key of the certificate authority, which is fine on your machine and nowhere else. `mycelium doctor` says so
as `id.ca_key_off_node`.
