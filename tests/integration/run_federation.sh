#!/usr/bin/env bash
# The two-mesh federation suite (v3 item 2 PR 10b) — runs inside the runner container.
#
# Item 2's release gate (docs/design/federated-domains.md §13) with **process isolation** (one
# container per node) and a **real network severance** (`docker network disconnect`): discover,
# invoke, lose a gateway, sever every link, keep working locally, change permissions
# mid-partition, reconnect — and prove from membership tables, consensus state and connection
# tables that the meshes never merged. Every assertion reads a table from a node's own admin
# surface; none of them reads a log line.
#
# The runner drives the probe over `control`, a network the federation path never uses, so cutting
# `edge` severs the link under test without cutting the harness.
#
# Since adopter-surface Y7 every mesh node runs under `secure-multi-domain` (the compose file says
# what each carries): leg 0 reads each node's own `GET /gateway/guarantees` for the profile met, leg 2
# shows an exclusive outcome refused outside an electorate, and leg 10 starts a node that keeps its
# CA key on-node under the same profile and watches it refuse by name — that one requirement only.
# Leg 0 also searches every node's filesystem for a key that is not its own, and shows the partner
# side cannot reach the admin surface; leg 1 shows two doors refusing a call the catalogue let
# through (the evaluator; the body binding). The gateways serve HTTPS on the node identity's
# certificate; the runner reads them with `-k` (it holds no CA — it is the harness, not a member),
# while the probe pins each gateway's SPKI. The admin surface is plain HTTP on each node's mesh
# address, port 8301. **Only the six mesh nodes run under the profile:** the consumer is a bare
# client, so its side's facts (`fed.pinned`, `fed.caller_named`, `fed.partner_egress` on a node) are
# shown in-process only, carried to Y8.
#
# Style note, learned the hard way: every check runs a **shell function in this shell**. An earlier
# draft wrapped compound checks in `sh -c "post …"`, where the function does not exist — 26 checks
# failed for that reason alone while the code under test was fine.
set -uo pipefail

# Verification policy rule 3: each leg is a case. `leg N slug` prints `@@case@@ <suite>::<N-slug>` as the leg
# starts, and --list names the `leg` lines below on the host, without Docker.
if [ "${1:-}" = --list ]; then
    exec python3 "$(dirname "$0")/../../scripts/list-script-cases.py" "$0" tests/integration/run_federation.sh leg '{1}-{2}'
fi

PASS=0; FAIL=0
banner() { printf '\n\033[1;34m== %s ==\033[0m\n' "$1"; }
leg()    { echo "@@case@@ tests/integration/run_federation.sh::$1-$2"; shift 2; banner "$*"; }
ok()     { printf '\033[0;32mPASS\033[0m  %s\n' "$1"; PASS=$((PASS+1)); }
fail()   { printf '\033[0;31mFAIL\033[0m  %s\n' "$1"; FAIL=$((FAIL+1)); }
check()  {
    local label="$1"; shift
    if "$@" >/dev/null 2>&1; then
        ok "$label"
    else
        fail "$label"
        # A failing check that prints nothing costs a whole run to diagnose. If the last probe
        # response is on disk, show it: status is in the label's assertion, the body is here.
        [ -s /tmp/probe.out ] && sed 's/^/      last probe body: /' /tmp/probe.out | head -3 >&2
    fi
}

poll_until() {  # poll_until SECS CMD...
    local t="$1"; shift; local i=0
    while [ "$i" -lt "$t" ]; do
        if "$@" >/dev/null 2>&1; then return 0; fi
        sleep 1; i=$((i+1))
    done
    return 1
}

A1=172.30.0.11; A2=172.30.0.12; GW1=172.30.0.13; GW2=172.30.0.14; ROGUE=172.30.0.19
B1=172.31.0.11; B2=172.31.0.12
PROBE=http://172.33.0.21:8400
ALPHA_IDS="$A1:57000 $A2:57000 $GW1:57000 $GW2:57000"
BETA_IDS="$B1:57000 $B2:57000"

TOKEN=fed-suite-token   # the compose file's FED_GATEWAY_TOKEN, a fixture
admin() { curl -sf --max-time 10 "http://$1:8301/fed-admin/$2"; }
post()  { curl -skf --max-time 30 -X POST -H 'content-type: application/json' "$1" -d "$2"; }

# probe VERB [JSON] — POST to the probe's control API; body to /tmp/probe.out, status on stdout.
# The body default is spelled out rather than written `${2:-{}}`: in that form bash closes the
# expansion at the first `}` and appends a stray one, which silently corrupted every request that
# carried a body (and only those — which is why `connect` passed while `call` did not).
probe() {
    local verb="$1" data="${2-}"
    if [ -z "$data" ]; then data='{}'; fi
    curl -s --max-time 60 -o /tmp/probe.out -w '%{http_code}' \
         -X POST -H 'content-type: application/json' "$PROBE/$verb" -d "$data"
}
body() { jq -e "$1" /tmp/probe.out >/dev/null 2>&1; }

# -- predicates, all callable by `check` and `poll_until` ------------------------------------
test_peers()   { [ "$(admin "$1" tables | jq -r '.peers | length')" = "$2" ]; }
has_cap()      { admin "$1" tables | jq -e --arg k "cap/$A1:57000/demo/whoami" '.entries[] | select(.key | startswith($k))'; }
# holds_marker GATEWAY PROVIDER — the gateway holds the provider's caller-context marker (`sys/caller-context/{node}`),
# its promise to enforce the caller context. A gateway sends only to a provider whose marker it holds (#802): one that
# holds the capability but not yet the marker answers "skill not found", so the capability alone is not readiness. The
# two are separate keys, and a provider's first signed writes can be dropped by a gateway that has not yet learned its
# identity and arrive only with a later anti-entropy pull (the run of 2026-11-17 on #805: gw1 held `cap/` for a1 and
# not its marker, and the two leg-1 calls through gw1 were refused "skill not found"). With SWIM off that pull is the
# periodic re-sync: one pull per resync window from a forwarding member in turn, and the federation nodes run a 12 s
# window (`examples/federation_node.rs`: 4 s health interval × the default 3 eviction intervals); before #927 it never
# came for a settled peer.
holds_marker() { admin "$1" tables | jq -e --arg k "sys/caller-context/$2:57000" '.entries[] | select(.key == $k)'; }
commits()      { post "http://$1:8301/fed-admin/propose" "{\"slot\":\"$2\",\"value\":\"$3\"}" | jq -e '.committed == true'; }
# An exclusive outcome proposed to the whole cluster: refused, nothing committed (`cons.safety_profile`).
exclusive_refused() { post "http://$1:8301/fed-admin/propose" "{\"slot\":\"$2\",\"value\":\"x\",\"safety_sensitive\":true}" \
                        | jq -e '.committed == false and (.detail | startswith("ElectorateNotGoverned"))'; }
slot_absent()  { admin "$1" "committed/$2" | jq -e '.value == null'; }
kv_put()       { post "http://$1:8301/fed-admin/kv" "{\"key\":\"$2\",\"value\":\"$3\"}"; }
kv_is()        { admin "$1" "kv/$2" | jq -e --arg v "$3" '.value == $v'; }
link_is()      { curl -sf --max-time 10 "$PROBE/link" | jq -e --arg l "$1" '.link == $l'; }
retire_gw()    { post "$PROBE/retire" "{\"id\":\"$1\"}" | jq -e '.retired == true'; }
grant_both()   { post "http://$1:8301/fed-admin/policy" \
                   '{"revision":2,"grants":[["beta.example","demo/whoami"],["beta.example","demo/secret"]]}' \
                   | jq -e '.policy_revision == 2'; }
# The rogue runs the development posture (on-node CA, an open plain-HTTP gateway): it is a node
# holding beta's CA key, and the question is admission, not its own configuration.
rogue_alone()  { admin "$ROGUE" tables | jq -e '.peers | length == 0'; }
rogue_ready()  { curl -sf --max-time 5 "http://$ROGUE:8300/ready"; }
connect_ok()   { [ "$(probe connect)" = 200 ]; }

# guarantees IP — the node's own report, from its closed gateway (`fleet:read`; the token holds every scope).
guarantees()   { curl -skf --max-time 10 -H "authorization: Bearer $TOKEN" "https://$1:8300/gateway/guarantees"; }
# profile_met IP — started under `secure-multi-domain` rev 3, selected, and every id the profile requires present
# in the report and enforced or not applicable on this node. The count is the profile's own, read from the report
# (`.profile.required`), not pinned here: the revision is what pins the set.
profile_met()  { guarantees "$1" | jq -e '
    .started and .profile.name == "secure-multi-domain" and .profile.revision == 3 and .profile.selected
    and ((.profile.required | length) as $n | $n > 0
         and ([.profile.required[] as $r | .entries[] | select(.id == $r) | .resolution.state]
              | length == $n and all(. == "enforced" or . == "not_applicable")))
    and ([.entries[] | select(.id == "id.ca_key_off_node" or .id == "fed.domain_enforced" or .id == "gw.tls"
                                or .id == "ae.recorded_before_dispatch" or .id == "cons.safety_profile")
          | .resolution.state] | all(. == "enforced"))'; }
# edge_enforced IP — a gateway's edge-side federation facts are enforced, not merely not applicable.
edge_enforced() { guarantees "$1" | jq -e '[.entries[] | select(.id == "fed.body_bound" or .id == "fed.partner_slots"
                                                 or .id == "fed.catalogue_signed") | .resolution.state]
                                           | length == 3 and all(. == "enforced")'; }
# only_own_key CONTAINER NODE_ID — searching the node's whole filesystem, the one private key it can
# read is its own: no CA key, no other node's key (each node mounts only its own certificate volume).
only_own_key() {
    local own="/certs/$(echo "$2" | tr ':.' '__').key.pem" found
    found=$(docker exec "$1" sh -c "find / \( -path /proc -o -path /sys -o -path /dev \) -prune -o -type f \
              \( -name '*.key.pem' -o -name 'ca-key.pem' -o -name '*.key' \) -print" 2>/dev/null | sort)
    [ "$found" = "$own" ] || { echo "  $1 can read: $(echo $found)" >&2; return 1; }
}
# The partner side reaches a gateway on `edge`: the admin surface must not answer there — not on the
# gateway's listener (no such route, 404) and not on its own port (bound to the mesh address only).
probe_curl()   { docker exec mycelium-fed-beta-probe curl "$@"; }
admin_not_on_gateway() { [ "$(probe_curl -sk --max-time 10 -o /dev/null -w '%{http_code}' "https://$1:8300/fed-admin/tables")" = 404 ]; }
admin_unreachable()    { ! probe_curl -s --max-time 5 -o /dev/null "http://$1:8301/fed-admin/tables"; }
# unbound_refused GATEWAY_URL — a credential without a body digest, at an edge that requires one.
unbound_refused() {
    curl -s --max-time 30 -o /tmp/probe.out -X POST -H 'content-type: application/json' "$PROBE/call_unbound" \
         -d "{\"gateway\":\"$1\",\"export\":\"demo/whoami\"}" >/dev/null
    jq -e '(.body | tostring | contains("does not bind the request body")) and (.body.result == null)' /tmp/probe.out
}

# call_is STATUS JQ [JSON] — one federated call, asserting status and a fact about the body.
call_is() {
    local want="$1" filter="$2" data="${3-}"
    [ "$(probe call "$data")" = "$want" ] && body "$filter"
}

# never_merged "IPS" "FOREIGN_IDS" LABEL — the three legs, read from each node's own tables.
never_merged() {
    local ips="$1" foreign="$2" label="$3" rc=0 t
    for ip in $ips; do
        t=$(admin "$ip" tables) || { echo "  $label $ip: tables unreachable" >&2; return 1; }
        for f in $foreign; do
            if echo "$t" | jq -e --arg f "$f" '.peers | index($f)' >/dev/null 2>&1; then
                echo "  $label $ip: membership names foreign $f" >&2; rc=1
            fi
            if echo "$t" | jq -e --arg f "$f" '.connected_peers | index($f)' >/dev/null 2>&1; then
                echo "  $label $ip: connection table names foreign $f" >&2; rc=1
            fi
            if echo "$t" | jq -e --arg f "$f" \
                 '.entries[] | select((.key | contains($f)) or (.value | contains($f)))' >/dev/null 2>&1; then
                echo "  $label $ip: a cap/grp/sys/consensus entry names foreign $f" >&2; rc=1
            fi
        done
    done
    return $rc
}

# -- 0. Both meshes formed, each under its own CA ---------------------------------------------
leg 0 formation "0 . formation"
check "alpha a1 sees its three peers"  poll_until 90 test_peers "$A1" 3
check "alpha gw2 sees its three peers" poll_until 90 test_peers "$GW2" 3
check "beta b1 sees its one peer"      poll_until 90 test_peers "$B1" 1
check "alpha gw1 learned the provider's capability" poll_until 90 has_cap "$GW1"
check "alpha gw2 learned the provider's capability" poll_until 90 has_cap "$GW2"
for gw in $GW1 $GW2; do
    check "alpha $gw holds the provider's caller-context marker" poll_until 90 holds_marker "$gw" "$A1"
done
for ip in $A1 $A2 $GW1 $GW2 $B1 $B2; do
    check "$ip started under secure-multi-domain rev 3, every requirement met" profile_met "$ip"
done
check "alpha gw1's edge binds bodies, meters partners and signs its catalogue" edge_enforced "$GW1"
check "alpha gw2's edge binds bodies, meters partners and signs its catalogue" edge_enforced "$GW2"
for pair in alpha-a1=$A1 alpha-a2=$A2 alpha-gw1=$GW1 alpha-gw2=$GW2 beta-b1=$B1 beta-b2=$B2; do
    c=${pair%%=*}; ip=${pair#*=}
    check "mycelium-fed-$c can read its own key and no other (no CA key, no other node's)" only_own_key "mycelium-fed-$c" "$ip:57000"
done
for gw in 172.32.0.13 172.32.0.14; do
    check "from the partner side, $gw serves no /fed-admin on its gateway listener" admin_not_on_gateway "$gw"
    check "from the partner side, $gw's admin port is not reachable"                admin_unreachable "$gw"
done

# -- 1. Discover, invoke -----------------------------------------------------------------------
leg 1 discover-invoke "1 . discover, invoke"
check "before discovery a call is refused locally as a link refusal" \
      call_is 409 '.error == "link"' '{"export":"demo/whoami"}'
# `connect` writes /tmp/probe.out, so status and body are asserted in two steps.
if [ "$(probe connect)" = 200 ] && body '(.exports | sort) == ["demo/ledger","demo/whoami"]'; then
    ok "the signed catalogue is the grant, not the export list"
else
    fail "the signed catalogue is the grant, not the export list"
fi
check "the call crosses and the provider is told beta's principal" \
      call_is 200 '.reply == "federation:beta.example/svc/billing"' '{"export":"demo/whoami","repeatable":true}'
check "an ungranted export is refused locally, before any byte" \
      call_is 409 '.error == "resolve"' '{"export":"demo/secret"}'
check "a granted export the evaluator does not permit is refused at the door" \
      call_is 409 '.error == "refused" and (.detail | test("authority not established"; "i"))' '{"export":"demo/ledger","repeatable":true}'
check "a credential that does not bind its body is refused by the edge (fed.body_bound)" unbound_refused https://172.32.0.13:8300

# -- 2. Consensus in each mesh -----------------------------------------------------------------
leg 2 consensus-per-mesh "2 . consensus, per mesh"
check "alpha commits fed/alpha"        commits "$A1" "fed/alpha" alpha-1
check "beta commits fed/beta"          commits "$B1" "fed/beta"  beta-1
check "beta never learns alpha's slot" slot_absent "$B2"  "fed/alpha"
check "alpha never learns beta's slot" slot_absent "$GW2" "fed/beta"
check "an exclusive outcome outside an electorate is refused (alpha)" exclusive_refused "$A1" "fed/exclusive-alpha"
check "an exclusive outcome outside an electorate is refused (beta)"  exclusive_refused "$B1" "fed/exclusive-beta"

# -- 3. Never merged, at steady state with bytes crossing --------------------------------------
leg 3 never-merged-steady "3 . never merged (steady state)"
check "alpha's three tables name no beta node" never_merged "$A1 $A2 $GW1 $GW2" "$BETA_IDS" alpha
check "beta's three tables name no alpha node" never_merged "$B1 $B2" "$ALPHA_IDS" beta

# -- 4. Lose a gateway, then sever every link --------------------------------------------------
leg 4 lose-gateway-sever "4 . lose gw1, then sever every link"
docker stop mycelium-fed-alpha-gw1 >/dev/null
check "repeatable fails over to gw-2 with gw-1 stopped" \
      call_is 200 '.reply != null' '{"export":"demo/whoami","repeatable":true}'
docker network disconnect mycelium-fed-edge mycelium-fed-beta-probe
check "at-most-once with every link severed is DeliveryUnknown via gw-1 only" \
      call_is 409 '.error == "outcome" and (.debug | contains("gw-1")) and (.debug | contains("gw-2") | not)' \
      '{"export":"demo/whoami"}'
check "repeatable having tried every gateway is still unknown, not failed" \
      call_is 409 '.error == "outcome" and (.debug | contains("gw-1")) and (.debug | contains("gw-2"))' \
      '{"export":"demo/whoami","repeatable":true}'
if [ "$(probe connect)" = 409 ]; then ok "discovery cannot refresh with every link severed"
else fail "discovery cannot refresh with every link severed"; fi
check "the link reads Down" link_is Down

# -- 5. Keep working locally, both sides -------------------------------------------------------
leg 5 work-without-link "5 . both meshes keep working with no link"
kv_put "$A1" "local/alpha" "still here" >/dev/null
kv_put "$B1" "local/beta"  "still here" >/dev/null
check "alpha gossip converges a1 to a2" poll_until 30 kv_is "$A2" "local/alpha" "still here"
check "beta gossip converges b1 to b2"  poll_until 30 kv_is "$B2" "local/beta"  "still here"
check "alpha commits while partitioned" commits "$A2" "fed/alpha-partitioned" alpha-2
check "beta commits while partitioned"  commits "$B2" "fed/beta-partitioned"  beta-2

# -- 6. Change the grant mid-partition ---------------------------------------------------------
leg 6 grant-mid-partition "6 . change the grant while no link exists"
check "gw2 takes policy revision 2, granting demo/secret as well" grant_both "$GW2"

# -- 7. Reconnect ------------------------------------------------------------------------------
leg 7 reconnect "7 . reconnect"
docker network connect --ip 172.32.0.21 mycelium-fed-edge mycelium-fed-beta-probe
check "reconnected is not ready: refused until discovery refreshes" \
      call_is 409 '.error == "link"' '{"export":"demo/whoami","repeatable":true}'
if poll_until 30 connect_ok; then ok "discovery refreshes through gw-2 (gw-1 still dead)"
else fail "discovery refreshes through gw-2 (gw-1 still dead)"; fi
if body '.exports == ["demo/whoami","demo/secret"]'; then
    ok "the refreshed catalogue IS the grant changed mid-partition"
else
    fail "the refreshed catalogue IS the grant changed mid-partition"
fi
check "a repeatable call on the new grant fails over past dead gw-1" \
      call_is 200 '.reply == "federation:beta.example/svc/billing"' '{"export":"demo/secret","repeatable":true}'
check "at-most-once still pays the dead gateway once (the pool keeps no health memory)" \
      call_is 409 '.error == "outcome"' '{"export":"demo/secret"}'
check "retiring gw-1 is accepted" retire_gw gw-1
check "at-most-once now goes straight to gw-2" \
      call_is 200 '.reply == "federation:beta.example/svc/billing"' '{"export":"demo/secret"}'

# -- 8. Never merged, after the whole cycle ----------------------------------------------------
leg 8 never-merged-after "8 . never merged (after the cycle)"
check "alpha commits again after reconnect"   commits "$A1" "fed/alpha-after" alpha-3
check "alpha's live tables name no beta node" never_merged "$A1 $A2 $GW2" "$BETA_IDS" alpha
check "beta's tables name no alpha node"      never_merged "$B1 $B2" "$ALPHA_IDS" beta
check "beta learned no alpha slot after the cycle" slot_absent "$B1" "fed/alpha-after"
check "beta learned no alpha slot from before it" slot_absent "$B1" "fed/alpha"

# -- 9. The admission plant: beta's CA cannot join alpha ----------------------------------------
# Started here rather than by compose: it must not exist while the legs above run. The image and
# the volume are pinned names in the compose file precisely so this can name them.
leg 9 admission-plant "9 . admission plant"
docker rm -f mycelium-fed-rogue >/dev/null 2>&1
docker run -d --name mycelium-fed-rogue \
    --network mycelium-fed-alpha --ip "$ROGUE" \
    -v mycelium-fed-beta-ca:/ca \
    -e FED_ROLE=member -e FED_DOMAIN=alpha.example -e FED_CA_DIR=/ca -e FED_PROFILE=dev \
    -e MYCELIUM_HOSTNAME="$ROGUE" -e MYCELIUM_PORT=57000 -e MYCELIUM_HTTP_PORT=8300 \
    -e MYCELIUM_PEERS="$A1:57000,$A2:57000" \
    -e RUST_LOG=warn \
    mycelium-federation-node:test >/dev/null
check "the rogue node is up (so the negative below is about admission, not a dead container)" \
      poll_until 60 rogue_ready
sleep 10
check "the rogue, holding beta's CA, sees no alpha peer"      rogue_alone
check "alpha a1 neither peers with nor connects to the rogue" never_merged "$A1" "$ROGUE:57000" alpha
docker rm -f mycelium-fed-rogue >/dev/null 2>&1

# -- 10. The profile plant: a node keeping its CA key refuses to start under the profile -------
# Everything the fleet's nodes carry except the off-node certificate: the CA generated in a
# directory the node holds (`FED_CA_DIR`). `start()` must refuse, naming `id.ca_key_off_node`, and
# the node must never come up. The positive half is leg 0: the same profile admits the fleet.
leg 10 profile-plant "10 . profile plant"
docker rm -f mycelium-fed-unmet >/dev/null 2>&1
docker run -d --name mycelium-fed-unmet \
    --network mycelium-fed-alpha --ip 172.30.0.18 \
    -e FED_ROLE=member -e FED_DOMAIN=alpha.example -e FED_CA_DIR=/tmp/ca \
    -e FED_PROFILE=secure-multi-domain -e FED_GATEWAY_TOKEN="$TOKEN" -e FED_EGRESS_HOSTS=beta.example \
    -e MYCELIUM_HOSTNAME=172.30.0.18 -e MYCELIUM_PORT=57000 -e MYCELIUM_HTTP_PORT=8300 \
    -e RUST_LOG=warn \
    mycelium-federation-node:test >/dev/null
unmet_exited() { [ "$(docker inspect -f '{{.State.Status}}' mycelium-fed-unmet)" = exited ]; }
unmet_code()   { [ "$(docker inspect -f '{{.State.ExitCode}}' mycelium-fed-unmet)" = 3 ]; }
# Exactly one requirement unmet, and it is the CA key: the plant changes that one thing.
unmet_named()  { docker logs mycelium-fed-unmet 2>&1 | grep 'start refused under profile secure-multi-domain' \
                   | grep -F '1 requirement(s) unmet: [id.ca_key_off_node: ' | grep -qv '\], \['; }
check "the node with its CA key on-node exits rather than serving" poll_until 60 unmet_exited
check "its exit is the start refusal (code 3), not a crash"        unmet_code
check "the refusal names id.ca_key_off_node and no other requirement" unmet_named
docker logs mycelium-fed-unmet 2>&1 | grep 'start refused' | head -c 600 | sed 's/^/      /'; echo
docker rm -f mycelium-fed-unmet >/dev/null 2>&1

banner "summary"
printf 'PASS=%d FAIL=%d\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
