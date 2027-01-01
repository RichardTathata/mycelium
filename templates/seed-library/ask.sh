# sh ask.sh SEED [SECONDS]: ask the desk who offers the tool seeds-lookup, and call the tool through the desk. With SECONDS,
# try again until somebody answers, and fail if nobody has when the time is over.
set -eu
desk=http://127.0.0.1:8360
left=${2:-0}
while :; do
  node=$(curl -s "$desk/gateway/capability/resolve?ns=tool&name=seeds-lookup" | tr ',' '\n' | grep -o '"node_id":"[^"]*"' | head -n 1 | cut -d '"' -f 4) || true
  if [ -n "$node" ]; then
    answer=$(curl -s "$desk/mcp" -H 'Content-Type: application/json' \
      -d "{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"tools/call\", \"params\": {\"name\": \"seeds-lookup\", \"arguments\": {\"seed\": \"$1\"}}}") || true
    text=$(printf '%s\n' "$answer" | sed -n 's/.*"text":"\\"\([^"\\]*\)\\"".*/\1/p')
    if [ -n "$text" ]; then
      echo "$node answers: $text"
      exit 0
    fi
  fi
  if [ "$left" -le 0 ]; then
    echo "nobody answers for seeds-lookup${node:+ ($node: $answer)}"
    [ -z "${2:-}" ]; exit
  fi
  left=$((left - 1))
  sleep 1
done
