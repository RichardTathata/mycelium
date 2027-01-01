#!/usr/bin/env bash
# The first example, run as its page says: every bash block of docs/examples/first-fleet.md, in order, in one shell.
#
#   examples/first_fleet/ci_smoke.sh BIN_DIR    with the three programs built from this checkout (`mycelium`,
#                                               `mycelium-stem`, `mycelium-artifact`): the first block, which downloads
#                                               a release, is left out, and its files are laid out here instead
#   FIRST_FLEET_RELEASE=URL …/ci_smoke.sh       the whole page, against the release at that download address
set -euo pipefail
cd "$(dirname "$0")/../.."
if [ "${1:-}" = --list ]; then echo "@@case-list@@ examples/first_fleet/ci_smoke.sh::the_page"; exit 0; fi
repo=$PWD; work=$(mktemp -d); export HOME=$work
trap 'jobs -p | xargs -r kill 2>/dev/null || true; tail -n 40 "$work"/my-library/*.log 2>/dev/null || true; rm -rf -- "$work"' EXIT
python3 - "$repo/docs/examples/first-fleet.md" "$work" <<'PY'
import re, sys
blocks = re.findall(r'^```bash\n(.*?)^```$', open(sys.argv[1]).read(), re.S | re.M)
assert len(blocks) >= 6, len(blocks)
open(sys.argv[2] + '/install.sh', 'w').write(blocks[0])
open(sys.argv[2] + '/page.sh', 'w').write('\n'.join(blocks[1:]))
PY
cd "$work"
if [ -n "${FIRST_FLEET_RELEASE:-}" ]; then
  sed -i "s#^R=.*#R=$FIRST_FLEET_RELEASE#; s#^P=.*#P=${PLATFORM:-linux-x86_64}#" install.sh
  source ./install.sh
else
  bin=$(cd "$repo" && cd "${1:?the directory of the built programs}" && pwd); export PATH="$bin:$PATH"
  cp "$repo/mycelium-wasm-host/tests/fixtures/seeds_lookup_component.wasm" seeds-lookup.wasm
  sha256sum seeds-lookup.wasm > SHA256SUMS
fi
echo "@@case@@ examples/first_fleet/ci_smoke.sh::the_page"
source ./page.sh
cd "$work"
# An answer that did not come has stopped the script before this line: `ask.sh SEED SECONDS` fails then.
echo "first example: PASS"
