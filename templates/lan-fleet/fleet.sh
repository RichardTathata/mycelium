#!/usr/bin/env bash
# fleet.sh — make and run the fleet that `nodes.conf` lists. `MYCELIUM` is the `mycelium` binary (default: the one on PATH).
#
#   bash fleet.sh setup         the CA, for each node that has none a directory fleet/<name>/ to copy to its machine, and the list of
#                               all nodes in each node's file, unless you wrote a list of your own there
#   bash fleet.sh start <name>  run that node here in the background (its log: fleet/<name>/node.log)
#   bash fleet.sh stop <name>   stop it
#   bash fleet.sh doctor <name> what start() would say about that node
#   bash fleet.sh peers <name>  how many other nodes it knows, from its own gateway
set -euo pipefail
cd "$(dirname "$0")"
umask 077   # keys, tokens and a node's files are their owner's alone
M="${MYCELIUM:-mycelium}"
nodes() { sed -e 's/#.*//' -e '/^[[:space:]]*$/d' nodes.conf; }
value() { sed -n "s/^$2 = \"\{0,1\}\([^\"]*\)\"\{0,1\}\$/\1/p" "fleet/$1/node.toml"; }
named() { [ -n "${1:-}" ] && [ -d "fleet/$1" ] || { echo "name one of: $(nodes | awk '{print $1}' | tr '\n' ' ')(after setup)"; exit 2; }; }
case "${1:-}" in
  setup)
    [ -e ca ] || "$M" tls ca --out ca
    all=$(nodes)
    list=$(echo "$all" | awk '{printf "%s\"%s\"", sep, $2; sep = ", "}')
    # The list that setup wrote last: a node's line that is another is yours, and stays.
    before=$(cat fleet/.gateways 2>/dev/null || true); changed=""
    while read -r name at; do
      dir="fleet/$name"
      if [ ! -e "$dir" ]; then continue; fi
      if [ ! -f "$dir/node.toml" ]; then echo "$name: $dir/ has no node.toml: take the directory away and run setup again"; continue; fi
      has=$(sed -n 's/^gateways = \[\(.*\)\].*/\1/p' "$dir/node.toml")
      if [ "$has" = "$list" ]; then echo "$name: $dir/ is there, left as it is"
      elif [ "$has" = "$before" ]; then
        sed "s/^gateways = .*/gateways = [$list]/" "$dir/node.toml" > "$dir/node.toml.new"; mv "$dir/node.toml.new" "$dir/node.toml"
        changed="$changed $name"; echo "$name: $dir/node.toml has the new list of nodes: copy it to ${at%:*}, and start the node again"
      else echo "$name: $dir/ is there, left as it is, with a list of gateways of your own. Add a new node to it if programs use that node's gateway"; fi
    done <<< "$all"
    # What you gave the nodes that are there, a new one gets too: the authorities' keys, and your own list of gateways.
    yours=""; has=$list; first=""
    while read -r name _; do [ -f "fleet/$name/node.toml" ] && { first="fleet/$name/node.toml"; break; }; done <<< "$all" || true
    if [ -n "$first" ]; then
      yours=$(grep -E '^(membership|capability)_authorities = ' "$first" || true)
      has=$(sed -n 's/^gateways = \[\(.*\)\].*/\1/p' "$first")
    fi
    gateway=8361
    while read -r name at; do
      dir="fleet/$name"; http=$gateway; gateway=$((gateway + 1))
      if [ -e "$dir" ]; then continue; fi
      mkdir -p "$dir"
      "$M" tls issue --ca-dir ca --node "$at" --out "$dir/tls" > /dev/null
      cp ca/ca-cert.pem "$dir/tls/"          # the CA's certificate, never its key
      peers=$(echo "$all" | awk -v me="$at" '$2 != me {printf "%s\"%s\"", sep, $2; sep = ", "}')
      token=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
      sed -e "s/@ADDRESS@/${at%:*}/" -e "s/@PORT@/${at##*:}/" -e "s/@PEERS@/$peers/" -e "s/@NODES@/$has/" \
        -e "s/@CERT@/$(echo "$at" | tr ':.' '__')/g" -e "s/@HTTP_PORT@/$http/" -e "s/@TOKEN@/$token/" node.toml > "$dir/node.toml"
      while read -r line; do                 # before the first table, unless node.toml here has the line already
        if [ -z "$line" ] || grep -q "^${line%% =*} = " "$dir/node.toml"; then continue; fi
        awk -v l="$line" '!d && /^\[/ {print l "\n"; d = 1} {print}' "$dir/node.toml" > "$dir/node.toml.new"; mv "$dir/node.toml.new" "$dir/node.toml"
      done <<< "$yours"
      echo "$name: new. Copy $dir/ to the machine at ${at%:*}, and run there: mycelium -c node.toml"
    done <<< "$all"
    echo "$list" > fleet/.gateways
    if [ -n "$changed" ]; then echo "Copying a node.toml replaces the one on its machine: a line that was changed there alone is lost. Change it here, and copy it."; fi
    ;;
  start)
    named "${2:-}"; cd "fleet/$2"
    "$M" -c node.toml > node.log 2>&1 &
    echo $! > node.pid
    port=$(sed -n 's/^http_port = //p' node.toml)
    for _ in $(seq 1 100); do
      curl -fs "http://127.0.0.1:$port/health" > /dev/null 2>&1 && { echo "$2 is up"; exit 0; }
      kill -0 "$(cat node.pid)" 2>/dev/null || { cat node.log; exit 3; }
      sleep 0.2
    done
    echo "$2 did not come up in 20 s"; cat node.log; exit 1
    ;;
  stop)
    named "${2:-}"; [ -f "fleet/$2/node.pid" ] || exit 0
    pid=$(cat "fleet/$2/node.pid"); kill "$pid" 2>/dev/null || true
    for _ in $(seq 1 100); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
    rm -f "fleet/$2/node.pid"
    ;;
  doctor)
    named "${2:-}"; cd "fleet/$2"; "$M" doctor node.toml
    ;;
  peers)
    named "${2:-}"
    stats=$(curl -fsS -H "Authorization: Bearer $(value "$2" gateway_auth_token)" "http://127.0.0.1:$(value "$2" http_port)/stats")
    echo "$stats" | sed 's/.*"peers":\([0-9]*\).*/\1/'
    ;;
  *)
    sed -n '2,9p' "$0"; exit 2
    ;;
esac
