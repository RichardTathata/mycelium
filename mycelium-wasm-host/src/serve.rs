//! `[[serve]]` for a stem (design-time-tooling.md §16, X2): the declared form of
//! `mycelium-reason`'s `serve_model` bridge. While this node hosts the install a section names in
//! `while_live`, the prompt skill `{ns}/{name}` is registered over an OpenAI-compatible backend, so
//! an `InferenceRouter` resolves and calls it over `llm.invoke`; when the install goes — its probe
//! failed, a floor moved, the node is being drained — the skill is retracted with it and the router
//! fails over. Feature `llm`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use mycelium::{CapFilter, GossipAgent, LlmBackend, OpenAiBackend, PromptSkillHandle, PromptTemplate, ServeDecl};

fn is_live_here(agent: &GossipAgent, decl: &ServeDecl) -> bool {
    let Some(w) = &decl.while_live else { return true };
    let me = agent.node_id();
    agent.capabilities().resolve(&CapFilter::new(w.ns.as_str(), w.name.as_str())).iter().any(|(n, _)| n == me)
}

/// One task for all of a unit's `[[serve]]` sections: every `tick`, register what is live here and
/// retract what is not. Abort the task to retract everything.
///
/// `decls` carries each section with its bearer already resolved (`stem::resolve_serve_key`, at
/// start): a literal, a variable's value, a credential binding's placeholder (row L), or none. The key
/// is never logged.
pub fn spawn(agent: Arc<GossipAgent>, decls: Vec<(ServeDecl, Option<String>)>, tick: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut held: HashMap<usize, PromptSkillHandle> = HashMap::new();
        loop {
            for (i, (d, key)) in decls.iter().enumerate() {
                let live = is_live_here(&agent, d);
                if live && !held.contains_key(&i) {
                    // The node's own egress policy, so a redirect from the endpoint is re-checked
                    // on every hop (realignment repairs R3).
                    let mut backend = OpenAiBackend::new(
                        d.endpoint.clone(),
                        key.clone().unwrap_or_else(|| "none".into()),
                        d.model.clone(),
                    ).with_egress(agent.egress_policy());
                    // Post-360 plan row L: a `credential` arrives here as its placeholder; the node's
                    // gate attaches the value at the binding's host only.
                    if let Some(gate) = agent.egress_credentials() {
                        backend = backend.with_credentials(gate);
                    }
                    let backend: Arc<dyn LlmBackend> = Arc::new(backend);
                    let template = PromptTemplate {
                        system: String::new(),
                        user_template: "{{input}}".into(),
                        max_tokens: d.max_tokens.unwrap_or(256),
                        temperature: d.temperature.unwrap_or(0.7),
                        metadata: HashMap::new(),
                    };
                    match agent.llm().register_prompt_skill(d.ns.as_str(), d.name.as_str(), template, backend).await {
                        Ok(h) => {
                            tracing::info!(skill = %format!("{}/{}", d.ns, d.name), "serving: the install it waits for is live here");
                            held.insert(i, h);
                        }
                        Err(e) => tracing::warn!(error = %e, "serve: registering the prompt skill failed — retrying next tick"),
                    }
                } else if !live && held.remove(&i).is_some() {
                    tracing::info!(skill = %format!("{}/{}", d.ns, d.name), "serve: the install went away here — skill retracted");
                }
            }
            tokio::time::sleep(tick).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium::{Capability, GossipConfig, NodeId};

    fn decl(while_live: &str) -> (ServeDecl, Option<String>) {
        let d = serde_json::from_value(serde_json::json!({
            "ns": "llm", "name": "chat", "endpoint": "http://127.0.0.1:1/v1", "model": "m",
            "while_live": { "ns": "llm", "name": while_live },
        }))
        .expect("a [[serve]] section");
        (d, None)
    }

    async fn until(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..200 {
            if f() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        false
    }

    /// ER24 (R14-04): **two `[[serve]]` sections for one skill name keep it while either install is live.** They are
    /// held by index and registered by name; until ER10 the first one's retraction withdrew the name for both. A pin:
    /// ER10's per-registration withdrawal (`HeldKey`, the prompt registry's holders) closed it, so it passes on this
    /// branch's base — read, not reproduced here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_serve_sections_for_one_name_keep_the_skill_while_either_is_live() {
        let port = mycelium::test_util::alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.start().await.unwrap();
        let me = agent.node_id().clone();
        let serving = |a: &GossipAgent, name: &str| a.capabilities().resolve(&CapFilter::new("llm", name)).iter().any(|(n, _)| *n == me);
        let weights_a = agent.capabilities().advertise_capability(Capability::new("llm", "weights-a"), Duration::from_secs(5));
        let weights_b = agent.capabilities().advertise_capability(Capability::new("llm", "weights-b"), Duration::from_secs(5));
        let task = spawn(Arc::clone(&agent), vec![decl("weights-a"), decl("weights-b")], Duration::from_millis(50));
        assert!(until(|| serving(&agent, "chat")).await, "the skill is served while both installs are live");
        drop(weights_a);
        assert!(until(|| !serving(&agent, "weights-a")).await, "the first install went");
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(serving(&agent, "chat"), "the first section's retraction withdrew the skill the second still serves");
        }
        drop(weights_b);
        assert!(until(|| !serving(&agent, "chat")).await, "the last install's going retracts the skill");
        task.abort();
        agent.shutdown().await;
    }
}
