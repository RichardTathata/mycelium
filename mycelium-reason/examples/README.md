# Models in a fleet: examples

Nodes offer a model by its name, and a caller asks for the name and not for a machine. [Use Python, TypeScript or an agent framework](../../docs/develop/sdks-and-frameworks.md) has the background.

Without more, the model is a stand-in that repeats its question. The toolchain, and Ollama for a real model, are in the [shared setup](../../examples/README.md#shared-setup). All but the first run until you stop
them.

### `fleet_reasoning`

[Ask for a model, and not for a machine](../../docs/examples/fleet-reasoning.md) shows this run as a moving
diagram, walks through its code, and says what it does not show.

### `reason_node`

One node with a model and a gateway. The [LangGraph examples](../../examples/langgraph/README.md) use two of them.

```bash
BIND_PORT=7101 HTTP_PORT=8101 BLOB_DIR=/tmp/blobs-a cargo run -p mycelium-reason --example reason_node --features llm,gateway
```

Also: `BOOTSTRAP` is the address of a node to join, `MODEL` the name of the model, and `BLOB_QUOTA_BYTES` how much it may store, 1 GiB unless you say otherwise.

### `reheal_node`

The first node has a model. The second needs it, fetches it over the fleet, and offers it too. Stop the first one, and the second answers.

```bash
SERVE_MODEL=1 BIND_PORT=7301 HTTP_PORT=8301 BLOB_DIR=/tmp/reheal-a cargo run -p mycelium-reason --example reheal_node --features llm,gateway
REHEAL=1 BIND_PORT=7302 HTTP_PORT=8302 BOOTSTRAP=127.0.0.1:7301 BLOB_DIR=/tmp/reheal-b cargo run -p mycelium-reason --example reheal_node --features llm,gateway
```

What is fetched is a small stand-in, and no real model.

### `ollama_serve`

Offers a model that Ollama runs on this machine. Each node finds all others with the same model, and passes a request to the least busy one. Any program that speaks the OpenAI protocol can use it.

```bash
BIND_PORT=7201 HTTP_PORT=8201 cargo run -p mycelium-reason --features llm,gateway,ollama --example ollama_serve
BIND_PORT=7202 HTTP_PORT=8202 BOOTSTRAP=127.0.0.1:7201 cargo run -p mycelium-reason --features llm,gateway,ollama --example ollama_serve
curl -s http://127.0.0.1:8201/gateway/reason/v1/chat/completions -H 'content-type: application/json' \
  -d '{"model":"llama3","messages":[{"role":"user","content":"Name three root vegetables."}]}'
```

`MODEL` is `llama3` unless you say otherwise, and `OLLAMA_URL` is on this machine. CI does not run this one.

### `openai_serve`

The same for anything that speaks the OpenAI protocol: LM Studio, vLLM, a service in the cloud. To try it with nothing installed, take the stand-in of this repository:

```bash
python3 examples/community/mock_llm.py &
BIND_PORT=7211 HTTP_PORT=8211 cargo run -p mycelium-reason --features llm,gateway --example openai_serve
BIND_PORT=7212 HTTP_PORT=8212 BOOTSTRAP=127.0.0.1:7211 cargo run -p mycelium-reason --features llm,gateway --example openai_serve
curl -s http://127.0.0.1:8211/gateway/reason/v1/models          # "providers": 2
```

For a real one set `OPENAI_BASE_URL`, and `OPENAI_API_KEY` if it wants a key. Each node may use another one. If you ask one question after the other, the same node answers all of them, since none is busy. Ask several at
once to see them shared out.

For both: with `GOSSIP_GATEWAY_AUTH_TOKEN` set, a client has to give it as its key.
