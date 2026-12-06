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
port = int(os.environ.get("GOSSIP_HTTP_PORT") or re.search(r"^http_port\\s*=\\s*(\\d+)", open(sys.argv[2]).read(), re.M)[1])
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


def _template(tmp_path: Path, http_port: "int | None") -> tuple[Path, Path]:
    """A copy of the template with node.toml's http_port set to `http_port` (or removed), and the stand-in binary."""
    work = tmp_path / "governed-call-py"
    shutil.copytree(TEMPLATE, work)
    toml = work / "node.toml"
    line = "" if http_port is None else f"http_port = {http_port}"
    text, n = re.subn(r"(?m)^http_port\s*=\s*\d+.*$", line, toml.read_text())
    assert n == 1, "the template's node.toml sets http_port once"
    toml.write_text(text)
    fake = tmp_path / "fake-mycelium"
    fake.write_text(f"#!{sys.executable}\n{FAKE_NODE}")
    fake.chmod(0o755)
    return work, fake


def _run_until_health(work: Path, fake: Path, env: dict[str, str]) -> tuple[bool, str]:
    proc = subprocess.Popen(
        [sys.executable, "main.py"], cwd=work, env={"MYCELIUM_BIN": str(fake), "PATH": "/usr/bin:/bin", **env},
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
    return hit, out


def test_main_reads_the_gateway_port_from_node_toml(tmp_path: Path) -> None:
    port = _free_port()
    work, fake = _template(tmp_path, port)
    hit, out = _run_until_health(work, fake, {})
    assert hit, f"main.py never asked node.toml's http_port ({port}) for /health:\n{out}"


def test_gossip_http_port_overrides_node_toml_as_the_node_reads_it(tmp_path: Path) -> None:
    # #898's review: the node takes GOSSIP_HTTP_PORT over http_port (mycelium-core/src/config.rs), so main.py does too.
    port = _free_port()
    work, fake = _template(tmp_path, _free_port())
    hit, out = _run_until_health(work, fake, {"GOSSIP_HTTP_PORT": str(port)})
    assert hit, f"main.py never asked GOSSIP_HTTP_PORT ({port}) for /health:\n{out}"


def test_a_node_toml_without_http_port_is_refused_by_name(tmp_path: Path) -> None:
    work, _fake = _template(tmp_path, None)
    r = subprocess.run([sys.executable, "main.py"], cwd=work, env={"PATH": "/usr/bin:/bin"},
                       capture_output=True, text=True, timeout=30)
    assert r.returncode != 0
    assert "http_port" in r.stderr and "Traceback" not in r.stderr, r.stderr


def test_an_empty_gossip_http_port_is_unset(tmp_path: Path) -> None:
    port = _free_port()
    work, fake = _template(tmp_path, port)
    hit, out = _run_until_health(work, fake, {"GOSSIP_HTTP_PORT": ""})
    assert hit, f"an empty GOSSIP_HTTP_PORT did not fall back to node.toml's http_port ({port}):\n{out}"


def test_a_non_numeric_gossip_http_port_is_refused_by_name(tmp_path: Path) -> None:
    work, _fake = _template(tmp_path, _free_port())
    r = subprocess.run([sys.executable, "main.py"], cwd=work, env={"PATH": "/usr/bin:/bin", "GOSSIP_HTTP_PORT": "eighty"},
                       capture_output=True, text=True, timeout=30)
    assert r.returncode != 0
    assert "GOSSIP_HTTP_PORT" in r.stderr and "eighty" in r.stderr and "Traceback" not in r.stderr, r.stderr
