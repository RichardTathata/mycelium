//! Wedge ③ — artifact-aware resume, **demand half only**.
//!
//! A resumed graph's model dependencies follow it: the node picking up a suspended
//! thread declares `req/{node}/llm/{model}` (a gossiped [`RequirementHandle`]) and
//! structurally awaits a provider. The *install* half — provisioner, resource probes,
//! self-election, streaming the model in — is deployment wiring that already shipped in
//! `mycelium-wasm-host` (`model_deploy`); this crate only expresses the demand and
//! surfaces the provisioner's `llm/loading` progress tier (`pct` Integer attribute)
//! while the install runs.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use mycelium::{CapFilter, GossipAgent, NodeId, RequirementHandle};

/// A declared model dependency. RAII: dropping retracts the gossiped requirement.
pub struct ModelDependency {
    agent: Arc<GossipAgent>,
    model: String,
    _req: RequirementHandle,
}

/// Why [`ModelDependency::await_ready`] gave up.
#[derive(Debug)]
pub enum ResumeError {
    /// No provider appeared within the timeout. `last_progress` is the last observed
    /// `llm/loading` percentage, if any install was visibly underway.
    Timeout { last_progress: Option<i64> },
}

impl fmt::Display for ResumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResumeError::Timeout { last_progress: Some(pct) } => {
                write!(f, "timed out awaiting a model provider (install at {pct}%)")
            }
            ResumeError::Timeout { last_progress: None } => {
                write!(f, "timed out awaiting a model provider (no install in progress)")
            }
        }
    }
}

impl std::error::Error for ResumeError {}

/// Declare that this node needs `llm/{model}` served somewhere on the mesh. The
/// requirement gossips at `interval` and evaporates when the returned handle drops.
pub fn require_model(agent: &Arc<GossipAgent>, model: &str, interval: Duration) -> ModelDependency {
    let req = agent
        .capabilities()
        .declare_requirement(CapFilter::new("llm", model), interval);
    ModelDependency { agent: Arc::clone(agent), model: model.to_string(), _req: req }
}

impl ModelDependency {
    /// The model this dependency names.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Live providers of `llm/{model}` in the local capability view.
    pub fn providers(&self) -> Vec<NodeId> {
        self.agent
            .capabilities()
            .resolve(&CapFilter::new("llm", self.model.as_str()))
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    }

    /// Progress of an in-flight model install, if a provisioner advertises the
    /// `llm/loading` tier: the max `pct` Integer attribute across loading ads.
    pub fn loading_progress(&self) -> Option<i64> {
        self.agent
            .capabilities()
            .resolve(&CapFilter::new("llm", "loading"))
            .into_iter()
            .filter_map(|(_, cap)| match cap.attributes.get("pct") {
                Some(mycelium::CapValue::Integer(pct)) => Some(*pct),
                _ => None,
            })
            .max()
    }

    /// Structurally poll (~250 ms period) until at least one provider is live, or
    /// `timeout` elapses. Never a fixed sleep: returns as soon as the capability view
    /// shows a provider. The last poll is at the deadline, not up to a period past it.
    pub async fn await_ready(&self, timeout: Duration) -> Result<Vec<NodeId>, ResumeError> {
        poll_ready(timeout, || self.providers(), || self.loading_progress()).await
    }
}

/// The poll behind [`ModelDependency::await_ready`]: `providers` every [`POLL_PERIOD`] until it is
/// non-empty or `timeout` elapses.
async fn poll_ready(
    timeout: Duration,
    mut providers: impl FnMut() -> Vec<NodeId>,
    progress: impl Fn() -> Option<i64>,
) -> Result<Vec<NodeId>, ResumeError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let found = providers();
        if !found.is_empty() {
            return Ok(found);
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return Err(ResumeError::Timeout { last_progress: progress() });
        }
        // The last nap is what is left, not a whole period (R6-07): the wait ends at its deadline.
        tokio::time::sleep(POLL_PERIOD.min(deadline - now)).await;
    }
}

/// How often [`ModelDependency::await_ready`] looks at the capability view.
const POLL_PERIOD: Duration = Duration::from_millis(250);

#[cfg(test)]
mod tests {
    use super::*;

    /// R6-07 (engineering review): the wait ends at its deadline. The last nap was a whole period, so a
    /// 50 ms budget returned after 250 ms. Seen failing first (elapsed 250 ms).
    #[tokio::test(start_paused = true)]
    async fn the_wait_ends_at_its_deadline_not_a_period_later() {
        for budget_ms in [50u64, 300, 0] {
            let start = tokio::time::Instant::now();
            let got = poll_ready(Duration::from_millis(budget_ms), Vec::new, || None).await;
            assert!(matches!(got, Err(ResumeError::Timeout { last_progress: None })));
            assert_eq!(start.elapsed(), Duration::from_millis(budget_ms), "budget {budget_ms} ms");
        }
        // A provider that appears on the poll at the deadline is still found.
        let mut polls = 0;
        let me = NodeId::new("127.0.0.1", 1).unwrap();
        let got = poll_ready(Duration::from_millis(50), || { polls += 1; if polls == 2 { vec![me.clone()] } else { Vec::new() } }, || None).await;
        assert_eq!(got.unwrap(), vec![NodeId::new("127.0.0.1", 1).unwrap()]);
    }

    #[test]
    fn resume_error_display() {
        assert_eq!(
            ResumeError::Timeout { last_progress: Some(40) }.to_string(),
            "timed out awaiting a model provider (install at 40%)",
        );
        assert_eq!(
            ResumeError::Timeout { last_progress: None }.to_string(),
            "timed out awaiting a model provider (no install in progress)",
        );
    }
}
