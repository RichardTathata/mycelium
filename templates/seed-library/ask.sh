# sh ask.sh SEED [SECONDS]: ask the desk who offers seeds/lookup, and call the node it names. With SECONDS, try again
# until somebody answers or the time is over.
set -eu
desk=http://127.0.0.1:8360
left=${2:-0}
while :; do
  node=$(curl -s "$desk/gateway/capability/resolve?ns=seeds&name=lookup" | tr ',' '\n' | grep -o '"node_id":"[^"]*"' | head -n 1 | cut -d '"' -f 4) || true
  if [ -n "$node" ]; then
    answer=$(curl -s "$desk/gateway/rpc/call" -H 'Content-Type: application/json' \
      -d "{\"target\": \"$node\", \"method\": \"cap.invoke/seeds/lookup\", \"payload_b64\": \"$(printf %s "$1" | base64)\", \"timeout_secs\": 3}")
    text=$(echo "$answer" | grep -o '"result_b64":"[^"]*"' | cut -d '"' -f 4 | base64 -d) || true
    if [ -n "$text" ]; then
      echo "$node answers: $text"
      exit 0
    fi
  fi
  if [ "$left" -le 0 ]; then
    echo "nobody answers for seeds/lookup${node:+ ($node: $answer)}"
    exit 0
  fi
  left=$((left - 1))
  sleep 1
done
