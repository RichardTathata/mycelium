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
    # The lists that setup wrote itself: a node's line that is none of them is yours, and stays.
    # None of its lists is empty: `gateways = []` is always yours.
    mkdir -p fleet; ours() { [ -n "$1" ] && { [ "$1" = "$list" ] || { [ -f fleet/.gateways ] && grep -Fxq -- "$1" fleet/.gateways; }; }; }
    line() { sed -n "s/^$2 = \[\(.*\)\].*/\1/p" "$1"; }   # what a list in a node's file holds
    twice=$(echo "$all" | awk '{print $1; print $2}' | sort | uniq -d | tr '\n' ' ')
    if [ -n "$twice" ]; then echo "twice in nodes.conf: $twice- nothing is changed"; exit 1; fi
    first=""; new=""
    while read -r name at; do
      f="fleet/$name/node.toml"
      if [ ! -e "fleet/$name" ]; then new="$new $name"; continue; fi
      if [ ! -f "$f" ]; then echo "fleet/$name/ has no node.toml: take the directory away and run setup again"; exit 1; fi
      if [ ! -e "fleet/$name/tls/$(echo "$at" | tr ':.' '__').cert.pem" ]; then
        echo "$name: nodes.conf says $at, and its certificate in fleet/$name/tls/ is for another address. Mend the line; or, for a new address, take fleet/$name/ away. Nothing is changed"; exit 1
      fi
      for k in gateways membership_authorities capability_authorities; do
        if grep -q "^$k *=" "$f" && ! grep -q "^$k = \[.*\]" "$f"; then echo "$f: write \`$k = [ ... ]\` on one line, since setup reads it, and run setup again. Nothing is changed"; exit 1; fi
      done
      [ -n "$first" ] || first=$f
    done <<< "$all"
    # What you gave the nodes that are there, a new one gets too: the authorities' keys, from whichever has them, and your own list of gateways.
    yours=""; has=$list; missing=""
    for k in membership_authorities capability_authorities; do
      keys=""; who=""; without=""
      while read -r name at; do
        f="fleet/$name/node.toml"; if [ ! -f "$f" ]; then continue; fi
        # Up to the first `]`, which no key has: a comment behind the list may have one.
        here=$(sed -n "s/^$k = \[\([^]]*\)\].*/\1/p" "$f" | tr ',' '\n' | tr -d ' \t' | sed '/^$/d' | sort -u | tr '\n' ',' | sed -e 's/,$//' -e 's/,/, /g')   # whatever their order
        if echo "$here" | tr ',' '\n' | grep -qvE '^ *("[^"]*")?$'; then echo "$f: \`$k\` is no list of quoted names on one line. Mend it, and run setup again. Nothing is changed"; exit 1; fi
        if [ -z "$here" ]; then without="$without $name"
        elif [ -z "$keys" ]; then keys=$here; who=$name
        elif [ "$keys" != "$here" ]; then
          echo "$k is not the same in fleet/$who/node.toml and in $f: one of them counts removals, roles or policies that the other does not. Make them the same."
          if [ -n "$new" ]; then echo "setup does not choose for a new node (${new# }): run it again after that. Nothing is changed"; exit 1; fi
        fi
      done <<< "$all"
      if [ -n "$keys" ]; then yours="$yours$k = [$keys]
"; if [ -n "$without" ]; then missing="$missing$k: $who has it, and not:$without. Write \`$k = [$keys]\` before the first line in square brackets there, or in the place of an empty one, copy the file, and start the node again. Until then it ignores what that authority signs.
"; fi; fi
    done
    if [ -n "$first" ] && grep -q '^gateways = ' "$first" && ! ours "$(line "$first" gateways)"; then has=$(line "$first" gateways); fi
    # The new nodes first, whole and aside: an address that is none ends setup here, and nothing has changed.
    rm -rf fleet/.new; gateway=8361
    while read -r name at; do
      dir="fleet/.new/$name"; http=$gateway; gateway=$((gateway + 1))
      if [ -e "fleet/$name" ]; then continue; fi
      mkdir -p "$dir"
      "$M" tls issue --ca-dir ca --node "$at" --out "$dir/tls" > /dev/null || { rm -rf fleet/.new; echo "$name: no certificate for \`$at\`. Mend its line in nodes.conf, and run setup again. Nothing is changed"; exit 1; }
      cp ca/ca-cert.pem "$dir/tls/"          # the CA's certificate, never its key
      peers=$(echo "$all" | awk -v me="$at" '$2 != me {printf "%s\"%s\"", sep, $2; sep = ", "}')
      token=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
      sed -e "s/@ADDRESS@/${at%:*}/" -e "s/@PORT@/${at##*:}/" -e "s/@PEERS@/$peers/" -e "s/@NODES@/$has/" \
        -e "s/@CERT@/$(echo "$at" | tr ':.' '__')/g" -e "s/@HTTP_PORT@/$http/" -e "s/@TOKEN@/$token/" node.toml > "$dir/node.toml"
      while read -r l; do                    # before the first table, unless node.toml here has the line already
        if [ -z "$l" ] || grep -q "^${l%% =*} = " "$dir/node.toml"; then continue; fi
        awk -v l="$l" '!d && /^\[/ {print l "\n"; d = 1} {print}' "$dir/node.toml" > "$dir/node.toml.new"; mv "$dir/node.toml.new" "$dir/node.toml"
      done <<< "$yours"
    done <<< "$all"
    # Then the list, in the files of the nodes that are there. Written down before, so that a setup that is cut off here knows its own lists.
    old=$(cat fleet/.gateways 2>/dev/null || true); printf '%s\n' ${old:+"$old"} "$list" > fleet/.gateways; changed=""
    while read -r name at; do
      dir="fleet/$name"
      if [ ! -e "$dir" ]; then
        mv "fleet/.new/$name" "$dir"; echo "$name: new. Copy $dir/ to the machine at ${at%:*}, and run there: mycelium -c node.toml"
      elif [ "$(line "$dir/node.toml" gateways)" = "$list" ]; then echo "$name: $dir/ is there, left as it is"
      elif ours "$(line "$dir/node.toml" gateways)"; then
        sed "s/^gateways = .*/gateways = [$list]/" "$dir/node.toml" > "$dir/node.toml.new"; mv "$dir/node.toml.new" "$dir/node.toml"
        changed=yes; echo "$name: $dir/node.toml has the new list of nodes: copy it to ${at%:*}, and start the node again"
      elif grep -q '^gateways = ' "$dir/node.toml"; then echo "$name: $dir/ is there, left as it is, with a list of gateways of your own. Add a new node to it if programs use that node's gateway"
      else echo "$name: $dir/ is there, left as it is, and its file has no \`gateways\`: add \`gateways = [$list]\`"; fi
    done <<< "$all"
    echo "$list" > fleet/.gateways; rm -rf fleet/.new
    printf '%s' "$missing"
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
