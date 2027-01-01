# governed-call-py

The ready-made node, used from Python. An agent called alice says what it offers, and writes a value. Another one, whose token has no right to write, is refused.

```sh
pip install "https://github.com/RichardTathata/mycelium/archive/refs/tags/{{MYCELIUM_TAG}}.tar.gz#subdirectory=mycelium-py"   # not on PyPI
python main.py                          # set MYCELIUM_BIN if `mycelium` is not on your PATH
```

You see that the declaration is taken, with `not_enforced: ['[[mandate]]', '[[rule]]']`, then `alice set demo/greeting: PERMITTED`, and `reader set demo/greeting: REFUSED 403`.

## What is where

| Path | What it is |
|---|---|
| `main.py` | the program: it starts the node, and stops it at the end |
| `node.toml` | the node's configuration, with two tokens |
| `units/purchaser.toml` | what alice offers, with a rule. One tool in it waits for a person's approval |
| `data/node.log` | the node's log |

To see the approval, go through [the first hour](https://github.com/RichardTathata/mycelium/blob/{{MYCELIUM_TAG}}/docs/develop/first-hour.md).

## What this does not show

The gateway checks whether a token may use an address, and no more. It does not look at what the call is about: this node has no rule attached, so the rule in the unit file is only written down. That is what `not_enforced` says. For
a rule that decides each call, take the template `governed-call`. `mycelium doctor node.toml` lists what this configuration enforces.
