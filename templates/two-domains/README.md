# two-domains

Two organisations, each with a fleet of its own, and one border between them. The food bank can say what is in its pantry. The community kitchen can say what it cooks today. Each asks the other through its gateway, and neither
becomes a member of the other's fleet.

```bash
export MYCELIUM=$(command -v mycelium)       # the ready-made program
bash fleet.sh setup                          # authorities, certificates, keys and tokens. Never commit ca/, certs/ and secrets/
bash fleet.sh start-all                      # four nodes; their logs are in data/
bash fleet.sh connect kitchen-gw             # the kitchen fetches the signed list of what the food bank offers
bash fleet.sh call kitchen-gw pantry/stock   # 200, and "for federation:kitchen.example/token:kitchen/planner: 40 crates …"
bash fleet.sh connect foodbank-gw && bash fleet.sh call foodbank-gw menu/today 'menu?'   # the other way round
bash fleet.sh guarantees kitchen-gw          # what this node says that it enforces
```

The node that does the work learns who asked at the other side, and its own rule decides.

## What is where

| Path | What it is |
|---|---|
| `federation.toml` | the agreement: what each side offers and to whom, whose key it trusts, where it calls |
| `nodes/<node>.toml` | the configuration of each node |
| `src/authority.rs` | the rules. **Put your own here** |
| `src/main.rs`, `src/fleet.rs` | the program of a node |
| `fleet.sh` | the steps above |
| `ca/` | the key of each authority. No node may have it |
| `certs/<node>/` | what one node gets: its certificate, its key, the certificate of its authority |
| `secrets/` | the keys with which each side signs its offers and calls, and the tokens |
| `exchange/` | what the two sides hand each other. There is no private key in it |

## Watch it refuse

| Try | What happens |
|---|---|
| three calls of `pantry/reserve` at once | each side carries two calls of the other, and refuses the third |
| `cargo run -- tamper kitchen-gw pantry/stock` | the text was changed after it was signed: refused |
| `cargo run -- replay kitchen-gw pantry/stock` | the same signed call a second time: refused |

With the wrong key for the other side, no connection comes about, and nothing of a call is sent:

```bash
bash fleet.sh stop
printf '%064d' 0 > exchange/foodbank-gw.pin && bash fleet.sh start-all
bash fleet.sh connect kitchen-gw              # 502 … "presented an unpinned key", "sent":false
```

Put the right one back. It is made from the certificate of the food bank's gateway:

```bash
bash fleet.sh stop kitchen-gw && "$MYCELIUM" tls pin certs/foodbank-gw/*.cert.pem > exchange/foodbank-gw.pin
bash fleet.sh start kitchen-gw && bash fleet.sh connect kitchen-gw && bash fleet.sh call kitchen-gw pantry/stock
```

`bash fleet.sh doctor <node>` says what a node enforces, before it starts. Stop the node first, since both want its journal. `mycelium doctor` alone reads only the file, and misses what the program adds.

## Only one organisation

Delete `nodes/kitchen-gw.toml`, `nodes/kitchen-1.toml` and the two `[domains."kitchen.example"…]` tables. From the food bank's table take `grants`, `trust` and `permit_actor`, and delete its table
`[domains."foodbank.example".partner."kitchen.example"]`. Set `profile = "secure-single-domain"` in the two files that are left. `setup`, `start-all`, `doctor` and `guarantees` then work for the one.

## What this does not show

- All of it is on one machine, where every program can read every directory. On real machines, a node gets only its own.
- A gateway remembers which signed calls it has served, in its memory. After a restart, and at a second gateway, it does not know them.
- No right is taken back here while work runs. For that see [this example](https://github.com/RichardTathata/mycelium/blob/{{MYCELIUM_TAG}}/docs/examples/authority-drain.md).
