#!/usr/bin/env python3
"""docs/reference/configuration.md names every setting of a node and its variable, and no other.

Every `pub` field of `GossipConfig` (mycelium-core/src/config.rs) has one row under "## The fields", every row is a
field, and the variables of the rows are `GossipConfig::ENV_OVERRIDES`. Run by `make check` and CI; its mutation suite
is scripts/test-check-configuration.py."""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CODE = 'mycelium-core/src/config.rs'
PAGE = 'docs/reference/configuration.md'


def check(root):
    code, page = (root / CODE).read_text(), (root / PAGE).read_text()
    errors = []
    struct = re.search(r'pub struct GossipConfig\s*\{(.*?)\n\}', code, re.S)
    fields = set(re.findall(r'^\s*pub (\w+)\s*:', struct.group(1), re.M)) if struct else set()
    listed = re.search(r'const ENV_OVERRIDES\s*:[^=]*=\s*&?\[(.*?)\]\s*;', code, re.S)
    variables = set(re.findall(r'"(GOSSIP_\w+)"', listed.group(1))) if listed else set()
    if not fields or not variables:
        return [f'{CODE}: no field of GossipConfig or no ENV_OVERRIDES found (the parser or the code changed)']
    section = re.search(r'^## The fields\n(.*?)(?=^## |\Z)', page, re.M | re.S)
    rows = re.findall(r'^\| (\w+) \|(.*)$', section.group(1) if section else '', re.M)
    names = [n for n, _ in rows if n != 'field']
    for name in sorted(fields - set(names)):
        errors.append(f'{PAGE}: the field `{name}` has no row')
    for name in sorted(set(names) - fields):
        errors.append(f'{PAGE}: the row `{name}` is no field of GossipConfig')
    for name in sorted({n for n in names if names.count(n) > 1}):
        errors.append(f'{PAGE}: the field `{name}` has more than one row')
    shown = {v for _, rest in rows for v in re.findall(r'`(GOSSIP_\w+)`', rest)}
    for name in sorted(variables - shown):
        errors.append(f'{PAGE}: the variable `{name}` is on no row')
    for name in sorted(shown - variables):
        errors.append(f'{PAGE}: the variable `{name}` is read by nothing')
    return errors


if __name__ == '__main__':
    found = check(ROOT)
    for e in found:
        print(f'check-configuration: {e}', file=sys.stderr)
    print(f'check-configuration: {len(found)} problem(s)')
    sys.exit(bool(found))
