# The wiki: examples

A neighbourhood council keeps its decisions in a wiki. Both examples answer questions from it, and say where the answer stands.

## `wiki_chat`

[Ask the council what it decided, and get the decision](../../docs/examples/wiki-chat.md) shows this run as a moving
diagram, walks through its code, and says what it does not show.

With documents of your own:

```bash
cargo run -p mycelium-wiki --example wiki_chat --features llm -- import --store DIR --group G --corpus mycelium-wiki/examples/corpus/council
cargo run -p mycelium-wiki --example wiki_chat --features llm -- ask    --store DIR --group G --mock "what was decided about the Elm Street bike lane?"
cargo run -p mycelium-wiki --example wiki_chat --features llm -- chat   --store DIR --group G --mock
```

To use a model, leave out `--mock`, and set `WIKI_CHAT_LLM_KEY`, and if needed `WIKI_CHAT_LLM_URL` and `WIKI_CHAT_LLM_MODEL`, for any service that speaks the OpenAI protocol.

## `wiki_council_viz`

A chat in the browser, at `http://127.0.0.1:8095/`, until you stop it. Four specialists read the same wiki, and each answers what belongs to it:

```bash
cargo run -p mycelium-wiki --example wiki_council_viz --features gateway,llm,metrics
```

It works without a model. Then it quotes the sentences it finds. For answers in whole sentences, start Ollama and fetch `llama3.2:1b`, or name another model in `WIKI_COUNCIL_MODEL`
([shared setup](../../examples/README.md#shared-setup)).
