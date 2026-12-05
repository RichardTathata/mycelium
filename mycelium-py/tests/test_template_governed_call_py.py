"""The ``governed-call-py`` template reaches its node where ``node.toml`` puts it (the engineering review's §9 low
batch, R25). No node needed: a stand-in for the binary listens where the configuration says.

``main.py`` carried ``PORT = 8300`` beside ``node.toml``'s ``http_port = 8300``: an adopter who moved the port in the
configuration — the file the template tells them to edit — got a program that waited a minute on the old port and
said the node never became healthy. ``main.py`` now reads ``http_port`` from ``node.toml``.
"""

from __future__ import annotations

import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

TEMPLATE = Path(__file__).resolve().parents[2] / "templates" / "governed-call-py"

# The stand-in for `mycelium -c node.toml`: reads http_port as a node would, answers /health, and notes the hit.
FAKE_NODE = """\
import os, re, sys
open("fake-node.pid", "w").write(str(os.getpid()))
from http.server import BaseHTTPRequestHandler, HTTPServer
port = int(re.search(r"^http_port\\s*=\\s*(\\d+)", open(sys.argv[2]).read(), re.M)[1])
class H(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/health":
            open("health-hit", "w").close()
        self.send_response(200); self.end_headers(); self.wfile.write(b"{}")
    do_POST = do_GET
    def log_message(self, *a): pass
HTTPServer(("127.0.0.1", port), H).serve_forever()
"""


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_main_reads_the_gateway_port_from_node_toml(tmp_path: Path) -> None:
    work = tmp_path / "governed-call-py"
    shutil.copytree(TEMPLATE, work)
    port = _free_port()
    toml = work / "node.toml"
    text, n = re.subn(r"(?m)^http_port\s*=\s*\d+", f"http_port = {port}", toml.read_text())
    assert n == 1, "the template's node.toml sets http_port once"
    toml.write_text(text)
    fake = tmp_path / "fake-mycelium"
    fake.write_text(f"#!{sys.executable}\n{FAKE_NODE}")
    fake.chmod(0o755)

    proc = subprocess.Popen(
        [sys.executable, "main.py"], cwd=work, env={"MYCELIUM_BIN": str(fake), "PATH": "/usr/bin:/bin"},
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    )
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline and not (work / "health-hit").exists() and proc.poll() is None:
            time.sleep(0.1)
        hit = (work / "health-hit").exists()
    finally:
        proc.kill()
        out = proc.communicate()[0].decode(errors="replace")
        pid_file = work / "fake-node.pid"
        if pid_file.exists():  # the stand-in main.py started; stop it by its own pid
            try:
                os.kill(int(pid_file.read_text()), signal.SIGKILL)
            except (ProcessLookupError, ValueError):
                pass
    assert hit, f"main.py never asked node.toml's http_port ({port}) for /health:\n{out}"
