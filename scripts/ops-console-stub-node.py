#!/usr/bin/env python3
"""A node that answers the Ops Console's routes with fixed values, for scripts/ops-console-render.sh's `values-*` cases.

  ops-console-stub-node.py <port> <listed origin>

The live fleet cannot be put in the states these cases need on demand: a node that hears no peer (its staleness is
unknown, and `/gateway/fleet` carries `max_staleness_ms: 0` with `staleness_known: false`), and a store hash past
2^53, which a JavaScript number cannot hold. This answers `/stats`, `/gateway/fleet` and `/gateway/kv/keys` with
those values and the CORS headers a gateway gives a listed origin, so the page's rendering of them can be read back
exactly. Every other route is a 404, as on a node that does not serve it.
"""
from __future__ import annotations

import json
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

# u64::MAX - 58, a prime: as a JavaScript number it reads 18446744073709552000.
STORE_HASH = 18446744073709551557
PEERS_KNOWN = 4

STATS = {
    "node_id": "stub", "peers": PEERS_KNOWN, "store_entries": 1, "task_count": 0, "cluster_name": "stub",
    "role_concentration_pct": None, "identity_anchor_conflicts": 0, "sys_namespace_violations": 0,
    "commit_conflicts": 0,
}
FLEET = {
    "observer": "stub",
    "view_confidence": {"observer": "stub", "peers_known": PEERS_KNOWN, "peers_heard": 0, "max_staleness_ms": 0,
                        "staleness_known": False, "self_degraded": False},
    "governed_groups": [], "group_sizes": [], "capability_coverage_gaps": [], "role_concentration": None,
    "opaque_node_pct": 0, "opaque_pairs": [], "membership_flaps": 0, "opacity_oscillations": 0,
    "throttle_graph": [], "store_entries": 1, "store_hash": STORE_HASH,
    "store_convergence": {"nodes_reporting": 0, "min_entries": 0, "max_entries": 0},
    "commit_conflicts": 0, "commit_conflict_slots": [],
}


def handler(origin: str):
    class Stub(BaseHTTPRequestHandler):
        def cors(self) -> None:
            if self.headers.get("Origin") == origin:
                self.send_header("Access-Control-Allow-Origin", origin)
                self.send_header("Vary", "Origin")

        def do_OPTIONS(self) -> None:  # noqa: N802 — the preflight a bearer header causes
            self.send_response(204)
            self.cors()
            self.send_header("Access-Control-Allow-Methods", "GET")
            self.send_header("Access-Control-Allow-Headers", "authorization")
            self.send_header("Access-Control-Allow-Private-Network", "true")
            self.end_headers()

        def do_GET(self) -> None:  # noqa: N802
            path = urlsplit(self.path).path
            body = {"/stats": STATS, "/gateway/fleet": FLEET, "/gateway/kv/keys": {"keys": []}}.get(path)
            if body is None:
                self.send_response(404)
                self.cors()
                self.end_headers()
                return
            data = json.dumps(body).encode()  # Python writes the u64 with every digit
            self.send_response(200)
            self.cors()
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def log_message(self, *_args) -> None:
            pass

    return Stub


def main(argv: list[str]) -> int:
    if len(argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    ThreadingHTTPServer(("127.0.0.1", int(argv[1])), handler(argv[2])).serve_forever()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
