# A unit file for each example

Each directory belongs to one example, and holds a [unit file](../../docs/reference/unit-file.md) for every program in it: what it offers, what it needs, and what it may host. Check that they fit together:

```sh
cargo run --features cli --bin mycelium -- wire-check examples/units/provisioning --library examples/units/provisioning/artifacts
```

Give `--library` only where there is a directory `artifacts/`. Without it, a program that waits for something to be installed is reported as `unwired requirement`. CI checks every directory in this way.

**Take one as a start for your own:** copy it, and change the names.

Some of the examples also run from these files alone, with the ready-made host in place of the example's own program. This needs Docker:

```sh
make examples-both-ways DEMO=provisioning      # or catalog, or mcp_toolgrowth
```

The key that these hosts trust, `keys/publisher.pem`, is public. Anybody can sign with it, so never trust it anywhere else.

Some examples have no directory here. They offer tools, roles or the services of a library, and no capability of their own. [`catalog`](catalog/README.md) has a page, since it
runs in two ways.

[Declaring a fleet](../../docs/operate/declaring-a-fleet.md) explains the files.
