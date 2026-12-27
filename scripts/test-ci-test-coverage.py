#!/usr/bin/env python3
"""Self-test for scripts/ci-test-coverage.py: synthetic job logs in each format the parser reads, and each
way a test can be known but not executed. Run: python3 scripts/test-ci-test-coverage.py (--list: its cases)"""
import importlib.util
import os
import subprocess
import sys
import tempfile

SUITE = "scripts/test-ci-test-coverage.py"
CASES = ["log-formats", "script-cases", "scripts-only-mode", "named-blocks", "exceptions-scope",
         "run-group-echo", "pytest-interleaved", "pytest-no-false-credit", "list-script-cases", "fetch-waits-for-the-listing", "fetch-retries-the-log", "fetch-gives-up", "fetch-gives-up-on-a-log",
         "fetch-skips-a-cancelled-job", "fetch-refuses-a-bad-wait"]
if sys.argv[1:] == ["--list"]:
    for c in CASES:
        print(f"@@case-list@@ {SUITE}::{c}")
    sys.exit(0)

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("cov", os.path.join(HERE, "ci-test-coverage.py"))
cov = importlib.util.module_from_spec(spec)
sys.modules["cov"] = cov
spec.loader.exec_module(cov)

E = "\x1b"
LOG = f"""2026-10-06T10:11:02.6189856Z {E}[1m{E}[92m     Running{E}[0m unittests src/lib.rs (target/debug/deps/mycelium_core-470e5ebc6310f251)
2026-10-06T10:11:02.7Z test a::ran ... ok
2026-10-06T10:11:02.7Z test a::failed ... FAILED
2026-10-06T10:11:02.7Z test a::ignored ... ignored, slow
2026-10-06T10:11:03Z      Running tests/gateway.rs (target/debug/deps/gateway-0123456789abcdef)
2026-10-06T10:11:03Z test signed ... ok
2026-10-06T10:11:04Z    Doc-tests mycelium_core
2026-10-06T10:11:04Z test mycelium-core/src/hlc.rs - hlc::Hlc (line 12) ... ok
2026-10-06T10:11:05Z tests/test_x.py::test_live SKIPPED (no node)
2026-10-06T10:11:05Z tests/test_x.py::test_free[1] PASSED [ 50%]
2026-10-06T10:11:06Z PASS tests/agent.test.ts
2026-10-06T10:11:06Z   MyceliumAgent
2026-10-06T10:11:06Z     ✓ sets a key (3 ms)
2026-10-06T10:11:06Z     ○ skipped needs a node
"""
UNIVERSE = f"""2026-10-06T10:20Z @@test-universe@@ begin
2026-10-06T10:20Z      Running unittests src/lib.rs (target/debug/deps/mycelium_core-ffffffffffffffff)
2026-10-06T10:20Z a::ran: test
2026-10-06T10:20Z a::only_with_tls: test
2026-10-06T10:20Z tests/test_x.py::test_never_collected_elsewhere
2026-10-06T10:20Z @@test-universe@@ end
2026-10-06T10:21Z @@test-universe@@ begin
2026-10-06T10:21Z /home/runner/work/mycelium/mycelium/mycelium-ts/tests/agent.test.ts
2026-10-06T10:21Z /home/runner/work/mycelium/mycelium/mycelium-ts/tests/live/gateway.test.ts
2026-10-06T10:21Z @@ts-test@@ tests/agent.test.ts::sets a key
2026-10-06T10:21Z @@ts-test@@ tests/live/gateway.test.ts::reads a key from a real node
2026-10-06T10:21Z @@test-universe@@ end
"""

# A script-style suite (verification policy rule 3): `--list` prints `@@case-list@@ <suite>::<case>` inside a
# universe block; a run prints `@@case@@ <suite>::<case>` as each case starts — anywhere on the line, since a
# Docker runner's lines come prefixed with the container's name.
SCRIPT_LOG = """2026-10-08T09:00Z @@test-universe@@ begin
2026-10-08T09:00Z @@case-list@@ examples/coop/ci_smoke.sh::mailbox_llm
2026-10-08T09:00Z @@case-list@@ examples/coop/ci_smoke.sh::stigmergy
2026-10-08T09:00Z @@case@@ examples/coop/ci_smoke.sh::listed_only
2026-10-08T09:00Z @@test-universe@@ end
2026-10-08T09:01Z @@case@@ examples/coop/ci_smoke.sh::mailbox_llm
2026-10-08T09:02Z runner-1  | @@case@@ tests/integration/run.sh::01_mesh_convergence
2026-10-08T09:02Z + echo '@@case@@ examples/coop/ci_smoke.sh::traced'
"""
SCRIPT_UNIVERSE = """2026-10-08T09:03Z @@test-universe@@ begin
2026-10-08T09:03Z @@case-list@@ tests/integration/run.sh::01_mesh_convergence
2026-10-08T09:03Z @@case-list@@ tests/integration/run.sh::02_mgmt_api
2026-10-08T09:03Z @@test-universe@@ end
"""


def case(name: str) -> None:
    print(f"@@case@@ {SUITE}::{name}", flush=True)


def script_cases() -> list[str]:
    executed, universe = set(), set()
    cov.scan(SCRIPT_LOG, executed, universe)
    cov.scan(SCRIPT_UNIVERSE, executed, universe)
    s = "script examples/coop/ci_smoke.sh::"
    i = "script tests/integration/run.sh::"
    expect_executed = {s + "mailbox_llm", i + "01_mesh_convergence", s + "traced"}
    expect_not_executed = {
        s + "stigmergy",          # listed, never printed its marker
        s + "listed_only",        # a marker inside a universe block is a listing, not a run
        i + "02_mgmt_api",        # listed by a Docker suite's --list, its runner never reached it
    }
    failures = []
    if executed != expect_executed:
        failures.append(f"script executed: extra {sorted(executed - expect_executed)}, "
                        f"missing {sorted(expect_executed - executed)}")
    if universe - executed != expect_not_executed:
        failures.append(f"script not executed: got {sorted(universe - executed)}")
    return failures


def run_cov(args: list[str], logs: list[str], exceptions: str = "") -> tuple[int, str]:
    """ci-test-coverage.py end to end over synthetic job logs, with its own exceptions file."""
    with tempfile.TemporaryDirectory() as d:
        os.mkdir(os.path.join(d, "logs"))
        for i, text in enumerate(logs):
            with open(os.path.join(d, "logs", f"{i}.log"), "w", encoding="utf-8") as f:
                f.write(text)
        exc = os.path.join(d, "exceptions.txt")
        with open(exc, "w", encoding="utf-8") as f:
            f.write(exceptions)
        r = subprocess.run([sys.executable, os.path.join(HERE, "ci-test-coverage.py"), *args, os.path.join(d, "logs")],
                           capture_output=True, text=True, env={**os.environ, "CI_TEST_COVERAGE_EXCEPTIONS": exc})
    return r.returncode, r.stdout


def expect(failures: list[str], name: str, got: tuple[int, str], want_rc: int, must_name: str = "") -> None:
    rc, out = got
    if rc != want_rc:
        failures.append(f"{name}: rc {rc}, want {want_rc}: {out.strip()[-400:]}")
    elif must_name and must_name not in out:
        failures.append(f"{name}: output does not name {must_name!r}: {out.strip()[-400:]}")


# The Docker workflow's jobs, each listing its own suite under a named block.
DOCKER_INTEGRATION = """@@test-universe@@ begin integration
@@case-list@@ tests/integration/run.sh::01_mesh_convergence
@@case-list@@ tests/integration/run.sh::02_mgmt_api
@@test-universe@@ end
mycelium-test-runner  | @@case@@ tests/integration/run.sh::01_mesh_convergence
"""
DOCKER_OVERLAY = """@@test-universe@@ begin overlay
@@case-list@@ tests/overlay/run.py::s11_task_auction
@@test-universe@@ end
runner-1  | @@case@@ tests/overlay/run.py::s11_task_auction
"""
REQUIRE_DOCKER = ["--scripts-only", "--require", "integration,overlay"]


def scripts_only_mode() -> list[str]:
    """The Docker workflow's mode, end to end: a listed case that never ran fails it, all run passes, and every
    required job's listing must be present and non-empty (M2: one listing per job, not one in total)."""
    failures = []
    ran_02 = "@@case@@ tests/integration/run.sh::02_mgmt_api\n"
    expect(failures, "--scripts-only, one listed case never ran",
           run_cov(REQUIRE_DOCKER, [DOCKER_INTEGRATION, DOCKER_OVERLAY]), 1, "tests/integration/run.sh::02_mgmt_api")
    expect(failures, "--scripts-only, every listed case ran",
           run_cov(REQUIRE_DOCKER, [DOCKER_INTEGRATION + ran_02, DOCKER_OVERLAY]), 0)
    expect(failures, "--scripts-only, one job's listing missing",
           run_cov(REQUIRE_DOCKER, [DOCKER_INTEGRATION + ran_02]), 1, "overlay")
    expect(failures, "--scripts-only, one job's listing empty",
           run_cov(REQUIRE_DOCKER, [DOCKER_INTEGRATION + ran_02,
                                    "@@test-universe@@ begin overlay\n@@test-universe@@ end\n"]), 1, "overlay")
    expect(failures, "--scripts-only without --require", run_cov(["--scripts-only"], [DOCKER_INTEGRATION + ran_02]), 1)
    return failures


# The CI workflow's three listings, named (M1): a guard that counted blocks passed with one of them missing.
FULL_RUN = """     Running unittests src/lib.rs (target/debug/deps/mycelium_core-470e5ebc6310f251)
test a::ran ... ok
PASS tests/agent.test.ts
    ✓ sets a key (3 ms)
@@case@@ scripts/test-x.sh::one
@@case@@ scripts/test-y.sh::docs
"""
FULL_RUST = """@@test-universe@@ begin rust-python
     Running unittests src/lib.rs (target/debug/deps/mycelium_core-ffffffffffffffff)
a::ran: test
@@test-universe@@ end
@@test-universe@@ begin docs
@@case-list@@ scripts/test-y.sh::docs
@@test-universe@@ end
"""
FULL_TS = """@@test-universe@@ begin typescript
@@ts-test@@ tests/agent.test.ts::sets a key
@@test-universe@@ end
"""
FULL_SCRIPTS = """@@test-universe@@ begin scripts
@@case-list@@ scripts/test-x.sh::one
@@test-universe@@ end
"""


def named_blocks() -> list[str]:
    failures = []
    expect(failures, "every listing present", run_cov([], [FULL_RUN, FULL_RUST, FULL_TS, FULL_SCRIPTS]), 0)
    expect(failures, "the TypeScript listing missing", run_cov([], [FULL_RUN, FULL_RUST, FULL_SCRIPTS]), 1, "typescript")
    expect(failures, "the scripts listing missing", run_cov([], [FULL_RUN, FULL_RUST, FULL_TS]), 1, "scripts")
    expect(failures, "the documentation tools' listing missing",
           run_cov([], [FULL_RUN, FULL_RUST.replace("begin docs", "begin"), FULL_TS, FULL_SCRIPTS]), 1, "docs")
    expect(failures, "the TypeScript listing bare (old form), so not the named one",
           run_cov([], [FULL_RUN, FULL_RUST, FULL_TS.replace("begin typescript", "begin"), FULL_SCRIPTS]), 1, "typescript")
    return failures


def exceptions_scope() -> list[str]:
    """L1: one exceptions file serves both workflows. A `script` exception is judged only where its suite is
    listed; elsewhere it is neither used nor stale. And it is still stale where its suite is listed and ran."""
    failures = []
    docker_exc = "script tests/integration/run.sh::02_mgmt_api — not in this workflow\n"
    expect(failures, "a Docker suite's exception is out of scope in the full run",
           run_cov([], [FULL_RUN, FULL_RUST, FULL_TS, FULL_SCRIPTS], docker_exc), 0)
    expect(failures, "the same exception is used in the Docker run",
           run_cov(REQUIRE_DOCKER, [DOCKER_INTEGRATION, DOCKER_OVERLAY], docker_exc), 0)
    expect(failures, "a full-run script exception and a Rust one are out of scope in the Docker run",
           run_cov(REQUIRE_DOCKER, [DOCKER_INTEGRATION + "@@case@@ tests/integration/run.sh::02_mgmt_api\n",
                                    DOCKER_OVERLAY],
                   "script scripts/test-x.sh::one — elsewhere\nrust src/lib.rs::mycelium_core::a::gone — elsewhere\n"), 0)
    expect(failures, "an exception for a listed suite whose case ran is stale",
           run_cov([], [FULL_RUN, FULL_RUST, FULL_TS, FULL_SCRIPTS], "script scripts/test-x.sh::one — ran anyway\n"),
           1, "scripts/test-x.sh::one")
    return failures


GH_STUB = """#!/usr/bin/env python3
# A stub `gh api …/jobs`: the jobs listing as the API answers it just after the needed jobs finish — eventually
# consistent. Job 1 is reported in_progress for the first LAG calls, then completed. STATE counts the calls.
import os, sys
state = os.environ["STUB_STATE"]; lag = int(os.environ["STUB_LISTING_LAG"])
n = int(open(state).read() or 0) + 1 if os.path.exists(state) else 1
open(state, "w").write(str(n))
if n > 50:
    # The clock is the test's (CLOCK), so a loop that forgot to sleep would never reach its deadline: stop it here.
    sys.exit("stub gh: asked for the listing more than 50 times")
first = "in_progress" if n <= lag else "completed"
print(f"1\\t{first}\\t{'' if first != 'completed' else 'success'}\\tTest")
for jid, name in ((2, "Embedded"), (3, "TypeScript SDK"), (4, "Scripts")):
    print(f"{jid}\\tcompleted\\tsuccess\\t{name}")
if os.environ.get("STUB_CANCELLED"):
    # a job cancelled in the runner queue: completed, no steps, and no log — ever
    print("5\\tcompleted\\tcancelled\\tWASM host confinement (macOS Seatbelt)")
print("9\\tin_progress\\t\\tTest coverage (observed)")
"""
CURL_STUB = """#!/usr/bin/env python3
# A stub `curl …/jobs/{id}/logs`: the first LAG fetches of job 1 answer 404 (the log blob not yet there), then
# the body. Other jobs answer at once. Bodies come from STUB_LOGS/<id>.
import os, signal, sys
jid = sys.argv[-1].rsplit("/", 2)[-2]
state = os.environ["STUB_STATE"] + ".curl." + jid; lag = int(os.environ["STUB_LOG_LAG"])
n = int(open(state).read() or 0) + 1 if os.path.exists(state) else 1
open(state, "w").write(str(n))
if n > 50:
    # As the stub gh: a retry that forgot to sleep would never reach its deadline, and it retries whatever fails here.
    os.kill(os.getppid(), signal.SIGTERM)
if (jid == "1" and n <= lag) or jid == "5":
    sys.stderr.write("curl: (22) The requested URL returned error: 404\\n"); sys.exit(22)
sys.stdout.write(open(os.path.join(os.environ["STUB_LOGS"], jid)).read())
"""

# Runs the script (argv[1:]) under a clock only its own sleeps move, so the wait and the poll are counted in polls and the
# time a stub takes to start on a loaded machine is no part of them. Two waits of 5 s real time failed `make check` with
# the machine at load 60 (#1189). `subprocess` is imported first: it keeps the real clock.
CLOCK = """
import runpy, subprocess, sys, time
now = [0.0]
def sleep(seconds): now[0] += seconds
time.monotonic, time.sleep = (lambda: now[0]), sleep
sys.argv = sys.argv[1:]
runpy.run_path(sys.argv[0], run_name="__main__")
"""


def run_fetch(listing_lag: int, log_lag: int, wait_s: str, poll_s: str = "1", cancelled: bool = False,
              ) -> tuple[int, str, int]:
    """ci-test-coverage.py --fetch against stub gh/curl, on the stub clock: (exit, output, number of listings asked for)."""
    with tempfile.TemporaryDirectory() as d:
        bin_dir, logs, dest = os.path.join(d, "bin"), os.path.join(d, "bodies"), os.path.join(d, "dest")
        os.mkdir(bin_dir); os.mkdir(logs)
        for name, text in (("gh", GH_STUB), ("curl", CURL_STUB)):
            p = os.path.join(bin_dir, name)
            with open(p, "w", encoding="utf-8") as f:
                f.write(text)
            os.chmod(p, 0o755)
        for jid, body in zip("1234", (FULL_RUN, FULL_RUST, FULL_TS, FULL_SCRIPTS)):
            with open(os.path.join(logs, jid), "w", encoding="utf-8") as f:
                f.write(body)
        exc = os.path.join(d, "exceptions.txt"); open(exc, "w").close()
        state = os.path.join(d, "state")
        env = {**os.environ, "PATH": bin_dir + os.pathsep + os.environ["PATH"], "GITHUB_REPOSITORY": "o/r",
               "GITHUB_RUN_ID": "1", "GH_TOKEN": "t", "STUB_STATE": state, "STUB_LOGS": logs,
               "STUB_LISTING_LAG": str(listing_lag), "STUB_LOG_LAG": str(log_lag),
               "CI_TEST_COVERAGE_EXCEPTIONS": exc, "CI_TEST_COVERAGE_WAIT_S": wait_s, "CI_TEST_COVERAGE_POLL_S": poll_s,
               **({"STUB_CANCELLED": "1"} if cancelled else {})}
        r = subprocess.run([sys.executable, "-c", CLOCK, os.path.join(HERE, "ci-test-coverage.py"), "--fetch", dest],
                           capture_output=True, text=True, env=env)
        listings = int(open(state).read()) if os.path.exists(state) else 0
    return r.returncode, r.stdout + r.stderr, listings


def fetch_cases(which: str) -> list[str]:
    failures = []
    if which == "listing":
        code, out, listings = run_fetch(listing_lag=2, log_lag=0, wait_s="5")
        if code != 0 or listings != 3:
            failures.append(f"a job the API still lists as in_progress just after it finished should be waited for "
                            f"(bounded): exit {code}, {listings} listing(s): {out[-400:]}")
    elif which == "log":
        code, out, _ = run_fetch(listing_lag=0, log_lag=2, wait_s="5")
        if code != 0:
            failures.append(f"a 404 on a finished job's log should be retried (bounded): exit {code}: {out[-400:]}")
    elif which == "give-up":
        # 5 s of wait polled every second is 6 listings: the first, then one per poll.
        code, out, listings = run_fetch(listing_lag=10_000, log_lag=0, wait_s="5")
        if code == 0 or "had not finished" not in out or listings != 6:
            failures.append(f"a job that never completes within the wait must still fail by name, polled, not spun: "
                            f"exit {code}, {listings} listing(s): {out[-400:]}")
    elif which == "give-up-log":
        # …and 5 s of it is 6 requests for a log that never comes.
        code, out, _ = run_fetch(listing_lag=0, log_lag=10_000, wait_s="5")
        if code != 1 or "in 6 attempt(s)" not in out:
            failures.append(f"a log that never comes within the wait must fail by name, polled, not spun: "
                            f"exit {code}: {out[-400:]}")
    elif which == "cancelled":
        # a job cancelled in the runner queue is `completed` with no log, for ever: it is not fetched, and the run
        # is judged on the logs that exist (its tests, if any were listed, then read as not executed)
        code, out, _ = run_fetch(listing_lag=0, log_lag=0, wait_s="1", cancelled=True)
        if code != 0:
            failures.append(f"a completed job with conclusion cancelled has no log and must not be waited for: "
                            f"exit {code}: {out[-400:]}")
    else:
        code, out, _ = run_fetch(listing_lag=0, log_lag=0, wait_s="abc")
        if code == 0 or "CI_TEST_COVERAGE_WAIT_S" not in out or "Traceback" in out:
            failures.append(f"a wait that is not a non-negative number must be refused by name: exit {code}: {out[-400:]}")
    return failures


def run_group_echo() -> list[str]:
    """L2: GitHub echoes a `run:` block's source between `##[group]Run …` and `##[endgroup]`. A marker written
    literally in that source is not a run of the case, and a universe mark there opens no block."""
    log = """2026-10-08T09:00Z ##[group]Run if false; then echo "@@case@@ examples/langgraph::06_deploy_reheal"; fi
2026-10-08T09:00Z echo "@@test-universe@@ begin scripts"
2026-10-08T09:00Z echo "@@case@@ examples/langgraph::05_traces"
2026-10-08T09:00Z shell: /usr/bin/bash -e {0}
2026-10-08T09:00Z ##[endgroup]
2026-10-08T09:00Z @@case@@ examples/langgraph::00_hello_skill
"""
    executed, universe = set(), set()
    before = len(cov.LISTED_BLOCKS)
    cov.scan(log, executed, universe)
    failures = []
    if executed != {"script examples/langgraph::00_hello_skill"}:
        failures.append(f"run-group echo: executed {sorted(executed)}")
    if len(cov.LISTED_BLOCKS) != before or universe != executed:
        failures.append(f"run-group echo: a universe mark in the step source opened a block ({cov.LISTED_BLOCKS[before:]}, "
                        f"{sorted(universe)})")
    return failures


def pytest_interleaved() -> list[str]:
    """#888: a stub server's traceback on stderr lands in the middle of pytest's `-v` progress line, which pytest
    writes in two pieces — the test id before the test runs, the verdict after. The id then ends one line and the
    verdict starts another, or socketserver's `-----` separator runs into the id. Each shape is a test that
    ran; a verdict that says SKIPPED is still a skip, and a pending id the next result line overtakes is not credited."""
    log = """2026-12-04T14:27:40.7147532Z tests/test_k.py::test_door[delete] PASSED [ 41%]
2026-12-04T14:27:40.7150217Z tests/test_k.py::test_door[set_with_min_acks] Traceback (most recent call last):
2026-12-04T14:27:40.7161114Z   File "/usr/lib/python3.12/socketserver.py", line 697, in process_request_thread
2026-12-04T14:27:40.7165148Z     self.wfile.write(data)
2026-12-04T14:27:40.7165810Z BrokenPipeError: [Errno 32] Broken pipe
2026-12-04T14:27:40.7165984Z ----------------------------------------
2026-12-04T14:27:41.2221078Z PASSED [ 41%]
2026-12-04T14:27:41.3Z tests/test_k.py::test_glued_end Exception ignored in: <socket>
2026-12-04T14:27:41.4Z BrokenPipeError: [Errno 32] Broken pipe
2026-12-04T14:27:41.45Z PASSED [ 42%]
2026-12-04T14:27:41.5Z ----------------------------------------tests/test_k.py::test_glued_start PASSED [ 43%]
2026-12-04T14:27:41.6Z tests/test_k.py::test_skipped_after_noise Traceback (most recent call last):
2026-12-04T14:27:41.7Z SKIPPED (no node) [ 44%]
2026-12-04T14:27:41.8Z tests/test_k.py::test_overtaken Traceback (most recent call last):
2026-12-04T14:27:41.9Z tests/test_k.py::test_next PASSED [ 45%]
2026-12-04T14:27:42.0Z PASSED [ 46%]
"""
    executed, universe = set(), set()
    cov.scan(log, executed, universe)
    k = "python tests/test_k.py::"
    want = {k + "test_door[delete]", k + "test_door[set_with_min_acks]", k + "test_glued_end", k + "test_glued_start",
            k + "test_next"}
    failures = []
    if executed != want:
        failures.append(f"pytest interleaved: extra {sorted(executed - want)}, missing {sorted(want - executed)}")
    # The overtaken id never got a verdict, so it is not known from this log (the collected universe knows it).
    if universe - executed != {k + "test_skipped_after_noise"}:
        failures.append(f"pytest interleaved: known and not executed {sorted(universe - executed)}")
    return failures


# #889's review: shapes the interleave-tolerant parser must not credit (a test counted as run that did not run is the
# one thing the gate must never do), and the ones it must still read. Each was run against the PR's first parser.
NO_FALSE_CREDIT = [
    # (name, log, executed, known and not executed)
    ("an id quoted in an assertion message", "E   AssertionError: tests/t.py::test_z PASSED\n", set(), set()),
    ("an -rA summary line whose message ends in a verdict word", "FAILED tests/t.py::test_a - assert state == ERROR\n",
     set(), set()),
    ("a skip reason holding a bracket and a verdict word",
     "tests/t.py::test_a Traceback (most recent call last):\nSKIPPED (needs [node] else FAILED path) [ 44%]\n",
     set(), {"test_a"}),
    ("an unrelated line with a verdict word and a percentage after a held id",
     "tests/t.py::test_a hello from -s\ncargo build ERROR something [ 50%]\n", set(), set()),
    ("a held id carried across a step boundary",
     "tests/t.py::test_hung Traceback (most recent call last):\n##[error]The operation was canceled.\n"
     "##[group]Run pytest other -v\npytest other -v\n##[endgroup]\n"
     "----------tests/t.py::test_b Exception ignored in: <socket>\nPASSED [ 10%]\n", {"test_b"}, {"test_b"}),
    ("a held id carried across a cargo target header",
     "tests/t.py::test_a Traceback\n     Running unittests src/lib.rs (target/debug/deps/mycelium-0123abcd)\n"
     "test foo ... ok\nPASSED [ 5%]\n", set(), set()),
    ("a held id carried across a universe marker",
     "tests/t.py::test_a Traceback\n@@test-universe@@ begin rust-python\n@@test-universe@@ end\nPASSED [ 5%]\n",
     set(), set()),
    ("a verdict run onto the end of noise is not taken (conservative: a false alarm, never a false credit)",
     "tests/t.py::test_a Traceback\nBroken pipePASSED [ 41%]\n", set(), set()),
    ("a shell trace naming an id", "+ pytest tests/t.py::test_a -v\nPASSED [ 5%]\n", set(), set()),
    ("a parametrised id with a space, split by a traceback", "tests/t.py::test_p[a b] Traceback\nPASSED [ 5%]\n",
     {"test_p[a b]"}, {"test_p[a b]"}),
]


def pytest_no_false_credit() -> list[str]:
    failures = []
    for name, log, want_run, want_known in NO_FALSE_CREDIT:
        executed, universe = set(), set()
        cov.scan(log, executed, universe)
        run = {k.split("::", 1)[1] for k in executed if k.startswith("python ")}
        known = {k.split("::", 1)[1] for k in universe if k.startswith("python ")}
        if run != want_run or known != want_known:
            failures.append(f"pytest no false credit, {name}: executed {sorted(run)} (want {sorted(want_run)}), "
                            f"known {sorted(known)} (want {sorted(want_known)})")
    return failures


def list_script_cases() -> list[str]:
    """L3: scripts/list-script-cases.py derives a suite's --list from its call sites. It reads the shell grammar
    (indentation, digits, a trailing `|| exit 1`, a continued line; not a heredoc or a comment), and a call site it
    cannot read — under `&&`/`if`, or with a variable for its case — fails the listing rather than dropping it."""
    good = """run_demo() { echo "$1"; }
run_demo "01 · a" alpha2 "x" || exit 1
  run_demo "02 · b" beta_3 "y"
run_demo "03 · c" \\
   gamma "z"
cat <<'EOT'
run_demo "nope" heredoc
EOT
# run_demo "comment" commented
echo run_demo not_a_call
"""
    failures = []

    def listing(text: str) -> tuple[int, str]:
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "suite.sh")
            with open(path, "w", encoding="utf-8") as f:
                f.write(text)
            r = subprocess.run([sys.executable, os.path.join(HERE, "list-script-cases.py"), path, "s.sh", "run_demo",
                                "{2}"], capture_output=True, text=True)
        return r.returncode, r.stdout

    rc, out = listing(good)
    want = "".join(f"@@case-list@@ s.sh::{c}\n" for c in ["alpha2", "beta_3", "gamma"])
    if rc != 0 or out != want:
        failures.append(f"list-script-cases: rc {rc}, listed {out!r}, want {want!r}")
    for name, bad in [("a call under &&", 'true && run_demo "x" delta\n'),
                      ("a call under if", 'if run_demo "x" delta; then :; fi\n'),
                      ("a variable case", 'run_demo "x" "$var"\n'),
                      ("no call at all", 'echo nothing\n')]:
        rc, out = listing(good + bad if name != "no call at all" else bad)
        if rc == 0:
            failures.append(f"list-script-cases accepted {name}: {out!r}")
    return failures


def main() -> int:
    case("log-formats")
    executed, universe = set(), set()
    cov.scan(LOG, executed, universe)
    cov.scan(UNIVERSE, executed, universe)
    lib = "rust src/lib.rs::mycelium_core::"
    expect_executed = {
        lib + "a::ran", lib + "a::failed",
        "rust tests/gateway.rs::gateway::signed",
        "rust doc:mycelium_core::mycelium-core/src/hlc.rs - hlc::Hlc (line 12)",
        "python tests/test_x.py::test_free[1]",
        "typescript tests/agent.test.ts::sets a key",
        "typescript-file tests/agent.test.ts",
    }
    expect_not_executed = {
        lib + "a::ignored",                                   # ignored
        lib + "a::only_with_tls",                             # listed by the compiler, never run
        "python tests/test_x.py::test_live",                  # skipped everywhere
        "python tests/test_x.py::test_never_collected_elsewhere",
        "typescript tests/agent.test.ts::needs a node",       # jest skip
        "typescript-file tests/live/gateway.test.ts",         # a suite that printed nothing: listed, never ran
        "typescript tests/live/gateway.test.ts::reads a key from a real node",  # a named test, listed by --json
    }
    failures = []
    # The join that matters: a TypeScript test listed by name and run by `--verbose` counts as executed.
    if "typescript tests/agent.test.ts::sets a key" not in universe:
        failures.append("the listed TypeScript test was not read into the universe")
    if executed != expect_executed:
        failures.append(f"executed: extra {sorted(executed - expect_executed)}, missing {sorted(expect_executed - executed)}")
    if universe - executed != expect_not_executed:
        failures.append(f"not executed: got {sorted(universe - executed)}")
    case("script-cases")
    failures += script_cases()
    case("scripts-only-mode")
    failures += scripts_only_mode()
    case("named-blocks")
    failures += named_blocks()
    case("exceptions-scope")
    failures += exceptions_scope()
    case("run-group-echo")
    failures += run_group_echo()
    case("pytest-interleaved")
    failures += pytest_interleaved()
    case("pytest-no-false-credit")
    failures += pytest_no_false_credit()
    case("list-script-cases")
    failures += list_script_cases()
    case("fetch-waits-for-the-listing")
    failures += fetch_cases("listing")
    case("fetch-retries-the-log")
    failures += fetch_cases("log")
    case("fetch-gives-up")
    failures += fetch_cases("give-up")
    case("fetch-gives-up-on-a-log")
    failures += fetch_cases("give-up-log")
    case("fetch-skips-a-cancelled-job")
    failures += fetch_cases("cancelled")
    case("fetch-refuses-a-bad-wait")
    failures += fetch_cases("bad-wait")
    for f in failures:
        print("FAIL", f)
    if not failures:
        print(f"test-ci-test-coverage: ok ({len(expect_executed)} executed, {len(expect_not_executed)} known and not "
              "executed; script cases: 3 executed, 3 not)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
