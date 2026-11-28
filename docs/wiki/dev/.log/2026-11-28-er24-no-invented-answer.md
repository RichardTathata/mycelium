## [2026-11-28] ingest | ER24 (first PR): the LLM bridge reports only what the provider gave

`src/agent/llm.rs` `OpenAiBackend::complete`: no choice → `LlmError::Api("no choices in LLM response")`; a first
choice with no string `content` → `LlmError::Api` naming `finish_reason`; a provider's own `""` stays `Ok`.
`src/agent/http/llm_bridge.rs`: `/gateway/llm/call` and `/gateway/llm/stream` answer a reply without a string `output`
as `no_output` (502 / error event), matching `call_prompt_skill`'s "missing output field". R14-04 (two `[[serve]]`
sections of one name) was closed by ER10's per-registration withdrawal; `serve::tests` pins it. Not built: D7's second
PR, the provider's refusal relayed in a field beside the content. Not changed: the AE execution record still reads a
`no_output` reply as `Completed` (`reply_reports_failure` looks for an `error` field in the provider's reply).

Pages: `docs/features/llm-prompt-skills.md`, `docs/guide/deprecations.md` §TBD-ER24, `CHANGELOG.md`.
