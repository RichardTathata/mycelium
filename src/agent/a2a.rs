//! A2A (Agent-to-Agent) protocol adapter — `a2a` feature.
//!
//! Exposes these HTTP endpoints:
//! - `GET  /.well-known/agent-card.json` — A2A discovery (the AgentCard), where A2A 0.3 and 1.0 clients
//!   read it
//! - `GET  /.well-known/agent.json`      — the same card at the pre-0.3 path, **kept for one release**
//!   (`deprecations.md` §46)
//! - `POST /a2a`                         — JSON-RPC 2.0 task dispatch
//!
//! The card is built dynamically from the live `cap/` KV prefix so late-joining
//! nodes are immediately discoverable without re-configuration. It names `/a2a` once per protocol
//! version it serves (`supportedInterfaces`), so a current client picks the 1.0 methods.
//!
//! ## JSON-RPC methods
//!
//! Three generations of the protocol are served on one endpoint, and every send runs the same doors —
//! the federation edge, the task reservation, the action evaluator, the presented mandate, the
//! evidence record — through [`dispatch_send`] (plan row N). A task is answered in the shapes of the
//! generation that created it: `tasks/get` on a task `message/send` created answers in 0.3's shapes.
//!
//! | A2A 1.0                | A2A 0.3        | pre-0.2 (one release)  | Behaviour                                   |
//! |------------------------|----------------|------------------------|---------------------------------------------|
//! | `SendMessage`          | `message/send` | `tasks/send`           | resolve the skill, call it, return the task |
//! | `SendStreamingMessage` | `message/stream` | `tasks/sendSubscribe` | SSE: submitted → working → completed/failed/canceled |
//! | `GetTask`              | `tasks/get`    | `tasks/get`            | the task, to the identity that created it   |
//! | `CancelTask`           | `tasks/cancel` | `tasks/cancel`         | cancel a pending task; completed is refused |
//!
//! **One reading of a task** (engineering review ER26). The task table is this gateway's record, and every answer
//! about a task is read from it after the write that decides it: a stream records `working` (and `input-required`)
//! before it says so; a cancel records `canceled`, which stays; and a send — unary or streamed — is answered what the
//! record says when it ends, so a send whose task was cancelled is answered `canceled`, as `tasks/get` and
//! `tasks/cancel` are. A send cannot ask to return before its task is done (D13): `configuration.blocking: false` and
//! `configuration.returnImmediately: true` are refused `-32004` by name.
//!
//! **Which skill.** The pre-0.2 methods take Mycelium's own `skillId` parameter. The 0.3 and 1.0 methods
//! read `metadata.skillId` — the message's, or the request's — and a message that names none reaches the
//! node's declared default skill (`GossipAgent::with_a2a_default_skill`), or is refused `-32602`. The
//! card's description says which. A presented mandate and an operation id ride where `tasks/send` takes
//! them in `params._meta`: in the request's `metadata._meta`. Each message is its own task: a message
//! naming a `taskId` is refused `-32004`, since every task here is complete when its send returns.

use axum::{
    Router,
    extract::State,
    response::{IntoResponse, Json, Sse},
    response::sse::{Event, KeepAlive},
    routing::{get, post},
};
use bytes::Bytes;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    convert::Infallible,
    sync::Arc,
    time::{Duration, Instant},
};
use tracing::warn;

use crate::agent::TaskCtx;
use super::gateway_caller::{self, GatewayDispatchError, ResolvedPrincipal};
use axum::Extension;
use crate::capability::CapFilter;
use crate::store::scan_kv_prefix;

// ── Wire types ────────────────────────────────────────────────────────────────

#[derive(Serialize)]
pub(crate) struct AgentCard {
    pub name:         String,
    /// What the agent is and how a message reaches a skill here (which `metadata.skillId` names, or
    /// the default skill) — the place A2A gives an agent to say so.
    pub description:  String,
    /// `/a2a`, once per protocol version served. A 0.3 or 1.0 client reads this and ignores `url`.
    #[serde(rename = "supportedInterfaces")]
    pub supported_interfaces: Vec<AgentInterface>,
    /// The pre-0.3 field, kept for clients that read only it (it names `/a2a` too).
    pub url:          String,
    pub version:      String,
    pub capabilities: A2aCapabilities,
    #[serde(rename = "defaultInputModes")]
    pub default_input_modes: Vec<&'static str>,
    #[serde(rename = "defaultOutputModes")]
    pub default_output_modes: Vec<&'static str>,
    pub skills:       Vec<AgentSkill>,
}

#[derive(Serialize)]
pub(crate) struct AgentInterface {
    pub url: String,
    #[serde(rename = "protocolBinding")]
    pub protocol_binding: &'static str,
    #[serde(rename = "protocolVersion")]
    pub protocol_version: &'static str,
}

#[derive(Serialize)]
pub(crate) struct A2aCapabilities {
    pub streaming: bool,
}

#[derive(Serialize)]
pub(crate) struct AgentSkill {
    pub id:          String,
    pub name:        String,
    pub description: String,
    /// Machine-readable JSON Schema for the skill's input, taken from the
    /// gossiped `skills/{ns}/{name}/{node}/input` entry when present.
    /// Additive extension to the A2A card: tool-calling frameworks use it to
    /// build properly-typed tools instead of guessing field names from prose.
    #[serde(rename = "inputSchema", skip_serializing_if = "Option::is_none", default)]
    pub input_schema: Option<Value>,
    /// Required by A2A 0.3's card schema (a 0.3 client refused the card without it — #633 review):
    /// the skill's namespace.
    pub tags: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Task {
    pub id:        String,
    pub status:    TaskStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<Artifact>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct TaskStatus {
    pub state: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Artifact {
    pub parts: Vec<Part>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[allow(dead_code)]
pub(crate) struct Message {
    pub role:  String,
    pub parts: Vec<Part>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Part {
    Text { text: String },
}

// ── Protocol generations ──────────────────────────────────────────────────────

/// The generation of the A2A protocol a method belongs to, which fixes the shapes its answers take
/// (plan row N). The pre-0.2 shapes are the ones `/a2a` has always answered; 0.3 tags each object
/// with a `kind` and names states in lower case; 1.0 is the protobuf JSON form, with
/// `TASK_STATE_*` names and a send's task wrapped as `{ "task": … }`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Generation {
    /// `tasks/send`, `tasks/sendSubscribe` — and `tasks/get`/`tasks/cancel` on a task they created.
    Legacy,
    /// `message/send`, `message/stream` — and `tasks/get`/`tasks/cancel` on a task they created.
    V03,
    /// `SendMessage`, `SendStreamingMessage`, `GetTask`, `CancelTask`.
    V10,
}

/// The protocol versions the card names for `/a2a`, newest first: a client takes the first it speaks.
const PROTOCOL_VERSIONS: [&str; 2] = ["1.0", "0.3"];

/// A task state as the generation spells it: the stored (pre-0.2) name, the same in 0.3, and
/// `TASK_STATE_*` in 1.0.
fn state_name(state: &str, generation: Generation) -> String {
    match generation {
        Generation::Legacy | Generation::V03 => state.to_string(),
        // `input-required` is `TASK_STATE_INPUT_REQUIRED` in 1.0: the hyphen becomes an underscore (#679's review).
        Generation::V10 => format!("TASK_STATE_{}", state.to_ascii_uppercase().replace('-', "_")),
    }
}

/// A text part: `{type: text}` before 0.2, `{kind: text}` in 0.3, the bare `{text}` in 1.0.
fn text_part(text: &str, generation: Generation) -> Value {
    match generation {
        Generation::Legacy => json!({ "type": "text", "text": text }),
        Generation::V03 => json!({ "kind": "text", "text": text }),
        Generation::V10 => json!({ "text": text }),
    }
}

/// The artifact a completed task carries, in the generation's shape. 0.3 and 1.0 require an
/// `artifactId`; a task has at most one artifact here, so it is derived from the task id.
fn render_artifact(task_id: &str, index: usize, artifact: &Artifact, generation: Generation) -> Value {
    let parts: Vec<Value> = artifact
        .parts
        .iter()
        .map(|Part::Text { text }| text_part(text, generation))
        .collect();
    match generation {
        Generation::Legacy => json!({ "parts": parts }),
        Generation::V03 | Generation::V10 => json!({ "artifactId": format!("{task_id}-{index}"), "parts": parts }),
    }
}

/// A task in the generation's shape. The pre-0.2 shape is the serialised [`Task`], unchanged.
fn render_task(task: &Task, context_id: &str, generation: Generation) -> Value {
    if generation == Generation::Legacy {
        return serde_json::to_value(task).unwrap_or(Value::Null);
    }
    let mut v = json!({
        "id": task.id,
        "contextId": context_id,
        "status": { "state": state_name(&task.status.state, generation) },
    });
    if generation == Generation::V03 {
        v["kind"] = json!("task");
    }
    if !task.artifacts.is_empty() {
        v["artifacts"] = Value::Array(
            task.artifacts.iter().enumerate().map(|(i, a)| render_artifact(&task.id, i, a, generation)).collect(),
        );
    }
    v
}

/// A send's result: the task itself before 1.0, `{ "task": … }` in 1.0 (`SendMessageResponse`).
fn render_send_result(task: &Task, context_id: &str, generation: Generation) -> Value {
    let rendered = render_task(task, context_id, generation);
    match generation {
        Generation::V10 => json!({ "task": rendered }),
        Generation::Legacy | Generation::V03 => rendered,
    }
}

/// One send, whatever generation asked for it: the shape [`dispatch_send`] and the stream run on.
#[derive(Clone)]
pub(crate) struct SendRequest {
    pub task_id:    String,
    pub context_id: String,
    pub skill_id:   String,
    /// What the skill receives: the first part's text, or its `data` re-serialised as compact JSON —
    /// keys sorted and numbers as `serde_json` holds them (an integer past `u64`/`i64` becomes an `f64`), so
    /// a `data` part does not reach the skill byte for byte, and a mandate's possession proof digests
    /// this form (guide 08, `deprecations.md` §46; #633 review, finding 3).
    pub text:       String,
    /// What the AE preflight and the mandate reader read: `{ "_meta": … }`, from `params._meta`
    /// before 0.3 and from the request's `metadata._meta` after.
    pub meta:       Value,
    pub generation: Generation,
}

impl SendRequest {
    /// A pre-0.2 `tasks/send` / `tasks/sendSubscribe`: the caller names the task id and the skill.
    fn legacy(state: &A2aState, params: &Value) -> Self {
        let task_id = params.get("id")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| new_task_id(&state.task_ctx.hlc));
        let skill_id = params.get("skillId")
            .or_else(|| params.get("skill_id"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let text = text_from_message(params.get("message").unwrap_or(&Value::Null));
        SendRequest {
            context_id: task_id.clone(),
            task_id,
            skill_id,
            text,
            meta: params.clone(),
            generation: Generation::Legacy,
        }
    }

    /// A 0.3 `message/send` / `message/stream` or a 1.0 `SendMessage` / `SendStreamingMessage`
    /// (`params` is `MessageSendParams` / `SendMessageRequest`; the two agree on every field read
    /// here). `Err` is the JSON-RPC error to answer, before anything is reserved or dispatched.
    fn current(state: &A2aState, id: &Option<Value>, params: &Value, generation: Generation) -> Result<Self, Value> {
        let invalid = |why: &str| jsonrpc_error(id.clone(), -32602, why);
        let Some(message) = params.get("message").filter(|m| m.is_object()) else {
            return Err(invalid("params.message is required"));
        };
        // Every task here is complete when its send returns, so there is no task to continue: a
        // `taskId` would otherwise have to mean either "replace that completed task" (the pre-0.2
        // re-send) or nothing at all.
        if message.get("taskId").and_then(Value::as_str).is_some_and(|t| !t.is_empty()) {
            return Err(jsonrpc_error(
                id.clone(),
                -32004,
                "each message is its own task at this agent and its task is complete when the send returns: \
                 send without taskId (name an earlier task in referenceTaskIds)",
            ));
        }
        // D13 (R9-08): for the same reason a send cannot ask to return before its task is done — 0.3's
        // `configuration.blocking: false`, or `configuration.returnImmediately: true`. Refused by name rather than
        // accepted and not honoured; either field absent, or asking to block, is the send it always was.
        let configuration = params.get("configuration");
        let non_blocking = configuration.and_then(|c| c.get("blocking")).and_then(Value::as_bool) == Some(false)
            || configuration.and_then(|c| c.get("returnImmediately")).and_then(Value::as_bool) == Some(true);
        if non_blocking {
            return Err(jsonrpc_error(
                id.clone(),
                -32004,
                "a non-blocking send (configuration.blocking false, or configuration.returnImmediately true) is not \
                 served: each task here is complete when its send returns; use message/stream or SendStreamingMessage \
                 to see it while it runs",
            ));
        }
        let named = |holder: Option<&Value>| -> Result<Option<String>, Value> {
            match holder.and_then(|m| m.get("metadata")).and_then(|m| m.get("skillId")) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.clone())),
                Some(_) => Err(invalid("metadata.skillId must be a string \"ns/name\"")),
            }
        };
        let skill_id = match (named(Some(message))?, named(Some(params))?) {
            (Some(a), Some(b)) if a != b => {
                return Err(invalid("the message's and the request's metadata.skillId name different skills"))
            }
            (Some(a), _) | (None, Some(a)) => a,
            (None, None) => match state.task_ctx.a2a_default_skill.get() {
                Some(default) => default.clone(),
                None => {
                    return Err(invalid(
                        "name the skill in metadata.skillId (\"ns/name\", one the agent card lists): \
                         this agent declares no default skill",
                    ))
                }
            },
        };
        let text = match message.get("parts").and_then(Value::as_array).and_then(|p| p.first()) {
            None => return Err(invalid("the message has no parts")),
            Some(part) => match (part.get("text"), part.get("data")) {
                (Some(Value::String(t)), _) => t.clone(),
                (_, Some(data)) => data.to_string(),
                _ => {
                    return Err(jsonrpc_error(
                        id.clone(),
                        -32005,
                        "a skill here reads a text or a data part; this message's first part is neither",
                    ))
                }
            },
        };
        let context_id = message.get("contextId")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| new_task_id(&state.task_ctx.hlc));
        let meta = params.get("metadata").and_then(|m| m.get("_meta")).cloned().unwrap_or(Value::Null);
        Ok(SendRequest {
            task_id: new_task_id(&state.task_ctx.hlc),
            context_id,
            skill_id,
            text,
            meta: json!({ "_meta": meta }),
            generation,
        })
    }
}

// ── In-memory task store ──────────────────────────────────────────────────────

pub(crate) struct A2aTask {
    pub task:       Task,
    /// The A2A context the task belongs to: the message's `contextId`, or one minted for it. The
    /// pre-0.2 shapes have no context and do not carry it.
    pub context_id: String,
    /// The protocol generation whose method created the task; `tasks/get` and `tasks/cancel`, which
    /// pre-0.2 and 0.3 share by name, answer in its shapes.
    pub generation: Generation,
    pub created_at: Instant,
    /// The principal that created the task (`tasks/send` / `tasks/sendSubscribe`), or `None` for an
    /// anonymous caller. `tasks/get` and `tasks/cancel` answer **only this identity**: ids are
    /// caller-chosen and therefore enumerable, and before this field any client could read another
    /// caller's completed artifact or cancel its task by naming the id. An anonymous task has no
    /// identity to answer to, so it is read only on the response that created it.
    pub owner:      Option<String>,
    /// `Some(token)` while the task is a **reservation** — its id claimed before the dispatch, so a
    /// second sender under the same id is refused rather than racing it (#587 F5). The completed
    /// task replaces it with `None`, as does a cancel's `canceled` record (ER26); a reservation whose send ends
    /// without one is removed by [`TaskReservation::settle`] (or its `Drop`), only if the token is still its own.
    pub pending:    Option<u64>,
    /// Identity-and-lifecycle I4, PR 3: the handle of the call this task's send dispatches — its `call:` term once
    /// the gateway mints one — which `tasks/cancel` revokes before it removes the task. `None` on a completed task.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    pub call:       Option<Arc<super::call_cancel::CallSink>>,
}

/// Reservation tokens: process-unique, never reused (not a draw — the replay seam holds no RNG here).
static RESERVATION_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A task id claimed for one send. Dropped without [`settle`](Self::settle) — an unwind, a stream whose task
/// was dropped — it removes the pending entry if that entry is still this one.
pub(crate) struct TaskReservation {
    tasks: Arc<papaya::HashMap<String, A2aTask>>,
    id:    String,
    context_id: String,
    generation: Generation,
    owner: Option<String>,
    /// `None` when the id already belonged to this caller (a re-send): nothing of ours to remove.
    token: Option<u64>,
    /// The reservation's call handle (I4, PR 3), which its dispatch is scoped with. `None` on a re-send.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    call: Option<Arc<super::call_cancel::CallSink>>,
}

/// **What a send's end became in this gateway's record of its task** (ER26): the one reading its sender is given,
/// which `tasks/get` and `tasks/cancel` give too. Each is the gateway's statement about its own record, never the
/// provider's stop (that is the cancel receipt's).
#[derive(Debug)]
pub(crate) enum Settled {
    /// The send's answer is the task's result, as recorded.
    Completed(Task),
    /// A cancel holds the record: the task is `canceled`, and its send is answered so.
    Canceled(Task),
    /// A cancel left the record pending — not recorded, or the call's outcome unknown: the task is kept, and how it
    /// ended is not known here.
    Undecided,
    /// The send produced no answer (refused, failed) and no cancel holds the record: the send's own error stands.
    Failed,
}

/// The answer a send gives when a cancel of its task left the record pending — not recorded, or the call's outcome
/// not known: neither `completed` nor `canceled` is known (ER26). The same code the cancel itself answers.
const UNDECIDED: &str = "a cancel of this task was not recorded, or how its call ended is not known here; the task is \
                         kept, so it can be cancelled again";

fn canceled_task(id: &str) -> Task {
    Task { id: id.to_string(), status: TaskStatus { state: "canceled".into() }, artifacts: vec![] }
}

impl TaskReservation {
    /// **Settle the send** (ER26): `answer` is the completed task its dispatch produced, or `None` for a send that
    /// ended without one (a refusal, a failed or timed-out dispatch). The reservation is spent, and the result is what
    /// the task's record now says — which its sender is answered, so the send, `tasks/get` and `tasks/cancel` agree:
    ///
    /// - **A cancel that has begun** (the call's handle says so; §9 O10, #821's review, F1) owns the record: the answer
    ///   is parked on the handle for it, the send waits until no cancel of the call is deciding
    ///   ([`CallSink::decided`](super::call_cancel::CallSink::decided)), and then answers **exactly what the record
    ///   says**: `canceled`, or `completed` with the result the cancel recorded — and a record still pending (a cancel
    ///   not recorded, or whose outcome is unknown) is `Undecided`, kept for a second cancel, never a terminal state.
    /// - Otherwise the completion is written **only over this send's own reservation** (or, for a pre-0.2 re-send,
    ///   only over the completed record it re-sends, or where there is none), and a send without an answer removes
    ///   only its own. A record that is not ours is read: a `canceled` record is the cancel's that won before this
    ///   send ended, and the send is answered `canceled` too. A record that is gone (evicted) leaves the send's own
    ///   answer.
    pub(crate) async fn settle(mut self, end: SendEnd) -> Settled {
        #[cfg(all(feature = "gateway", feature = "tls"))]
        if let Some(call) = self.call.clone().filter(|c| c.cancel_asked()) {
            #[cfg(test)]
            super::call_cancel::test_hooks::park_gate(&self.id).await;
            match end {
                SendEnd::Answer(task) => _ = call.park(&self.id, super::call_cancel::Parked::Answer(task)),
                SendEnd::Cancelled => _ = call.park(&self.id, super::call_cancel::Parked::Cancelled),
                SendEnd::Failed => {}
            }
            // Spent without touching the entry: the reservation's drop would remove it, and the cancel owns it now.
            self.token = None;
            call.decided().await;
            return match self.tasks.pin().get(&self.id) {
                Some(t) if t.pending.is_none() && t.task.status.state == "canceled" => Settled::Canceled(canceled_task(&self.id)),
                Some(t) if t.pending.is_none() && t.task.status.state == "completed" => Settled::Completed(t.task.clone()),
                _ => Settled::Undecided,
            };
        }
        let token = self.token.take();
        let record_holds_cancel = |tasks: &papaya::HashMap<String, A2aTask>, id: &str| {
            tasks.pin().get(id).is_some_and(|t| t.pending.is_none() && t.task.status.state == "canceled")
        };
        let SendEnd::Answer(task) = end else {
            // Removed only if still ours (the reservation's drop, done here so its outcome is read).
            let removed = match token {
                Some(token) => matches!(
                    self.tasks.pin().compute(self.id.clone(), |existing| match existing {
                        Some((_, t)) if t.pending == Some(token) => papaya::Operation::Remove,
                        _ => papaya::Operation::Abort(()),
                    }),
                    papaya::Compute::Removed(..)
                ),
                None => true,
            };
            return if !removed && record_holds_cancel(&self.tasks, &self.id) {
                Settled::Canceled(canceled_task(&self.id))
            } else {
                Settled::Failed
            };
        };
        // Built afresh for each attempt (ER26's round 2): papaya may run a `compute` closure more than once, and a value
        // taken out of an `Option` on the first attempt would leave a retry nothing to insert.
        let now = mycelium_core::sim_seam::mono_instant();
        let done = || A2aTask {
            task: task.clone(),
            context_id: self.context_id.clone(),
            generation: self.generation,
            created_at: now,
            owner: self.owner.clone(),
            pending: None,
            #[cfg(all(feature = "gateway", feature = "tls"))]
            call: None,
        };
        match token {
            // Only over our own reservation: a cancelled task's record is the cancel's, and stays so.
            Some(token) => {
                let written = matches!(
                    self.tasks.pin().compute(self.id.clone(), |existing| match existing {
                        Some((_, t)) if t.pending == Some(token) => papaya::Operation::Insert(done()),
                        _ => papaya::Operation::Abort(()),
                    }),
                    papaya::Compute::Updated { .. } | papaya::Compute::Inserted(..)
                );
                if !written && record_holds_cancel(&self.tasks, &self.id) {
                    return Settled::Canceled(canceled_task(&self.id));
                }
            }
            // A pre-0.2 re-send of a completed task (no reservation): only over that completed record, or where there
            // is none — never over a newer task's reservation or a cancel's record under the same id.
            None => {
                let written = matches!(
                    self.tasks.pin().compute(self.id.clone(), |existing| match existing {
                        Some((_, t)) if t.pending.is_some() || t.task.status.state != "completed" => papaya::Operation::Abort(()),
                        _ => papaya::Operation::Insert(done()),
                    }),
                    papaya::Compute::Updated { .. } | papaya::Compute::Inserted(..)
                );
                if !written && record_holds_cancel(&self.tasks, &self.id) {
                    return Settled::Canceled(canceled_task(&self.id));
                }
            }
        }
        Settled::Completed(task)
    }

    /// The handle to scope this reservation's dispatch with, if it has one.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    fn call(&self) -> Option<Arc<super::call_cancel::CallSink>> {
        self.call.clone()
    }

    /// What a stream uses to move this task's record through `working` and `input-required` before it says so.
    fn marker(&self) -> TaskMark {
        TaskMark { tasks: Arc::clone(&self.tasks), id: self.id.clone(), token: self.token }
    }
}

/// **A stream's status, recorded before it is said** (R9-02): the record of a task still pending under its own
/// reservation is moved to `state`, and only then does the stream emit it, so a `tasks/get` after the event reads the
/// same state. `false` once the record is no longer this send's (completed, cancelled): nothing is emitted.
#[derive(Clone)]
struct TaskMark {
    tasks: Arc<papaya::HashMap<String, A2aTask>>,
    id:    String,
    /// `None` on a pre-0.2 re-send of a completed task, which has no pending record of its own to move.
    token: Option<u64>,
}

impl TaskMark {
    fn set(&self, state: &str) -> bool {
        let Some(token) = self.token else { return true };
        // Retry-safe: each attempt builds its value from its own input.
        let tasks = self.tasks.pin();
        let moved = tasks.compute(self.id.clone(), |existing| match existing {
            Some((_, t)) if t.pending == Some(token) => papaya::Operation::Insert(A2aTask {
                task: Task { id: t.task.id.clone(), status: TaskStatus { state: state.to_string() }, artifacts: vec![] },
                context_id: t.context_id.clone(),
                generation: t.generation,
                created_at: t.created_at,
                owner: t.owner.clone(),
                pending: t.pending,
                #[cfg(all(feature = "gateway", feature = "tls"))]
                call: t.call.clone(),
            }),
            _ => papaya::Operation::Abort(()),
        });
        matches!(moved, papaya::Compute::Updated { .. })
    }
}

impl Drop for TaskReservation {
    fn drop(&mut self) {
        let Some(token) = self.token else { return };
        // Conditional: the entry may since be a completed task or a cancel's removal; touch only ours.
        self.tasks.pin().compute(self.id.clone(), |existing| match existing {
            Some((_, t)) if t.pending == Some(token) => papaya::Operation::Remove,
            _ => papaya::Operation::Abort(()),
        });
    }
}

/// Claim `task_id` for `owner` **before** any dispatch: a new id gets a pending entry owned by the
/// caller (atomically — `compute`, so two senders racing one new id cannot both pass); an id this
/// identity already owns is a re-send; an id another identity owns is `Err`. The check and the
/// claim are one step, so the dispatch `await` no longer sits between them.
fn reserve_task(
    state:      &A2aState,
    task_id:    &str,
    context_id: &str,
    generation: Generation,
    owner:      &Option<String>,
) -> Result<TaskReservation, Unclaimable> {
    let token = RESERVATION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(all(test, feature = "gateway", feature = "tls"))]
    super::call_cancel::test_hooks::RESERVED_TASKS.pin().insert(task_id.to_string(), state.task_ctx.node_id.to_string());
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let call = Arc::new(super::call_cancel::CallSink::of(super::call_cancel::DOOR_A2A, owner.as_deref(), [task_id, ""]));
    let guard = state.tasks.pin();
    let claimed = guard.compute(task_id.to_string(), |existing| match existing {
        Some((_, t)) if t.owner != *owner => papaya::Operation::Abort(Err(Unclaimable::Foreign)),
        // A re-send is a pre-0.2 notion: a task a 0.3 or 1.0 method created is its own message's,
        // and a `tasks/send` naming its id must not run the skill again and replace it (#633 review).
        Some((_, t)) if t.generation != Generation::Legacy || generation != Generation::Legacy => {
            papaya::Operation::Abort(Err(Unclaimable::NotResendable))
        }
        // A re-send of a task still in flight starts no second call (#799's review, M2): its cancel would reach only
        // the first, and the second's answer would write the cancelled task back. It is answered the pending task.
        Some((_, t)) if t.pending.is_some() => papaya::Operation::Abort(Err(Unclaimable::InFlight)),
        // A cancelled task's record (ER26) is re-sent as a new task under its id, with a reservation of its own — so
        // the re-send can be cancelled in its turn, as it could when the cancel removed the record.
        Some((_, t)) if t.task.status.state != "canceled" => papaya::Operation::Abort(Ok(())),
        _ => papaya::Operation::Insert(A2aTask {
            task: Task { id: task_id.to_string(), status: TaskStatus { state: "submitted".into() }, artifacts: vec![] },
            context_id: context_id.to_string(),
            generation,
            created_at: mycelium_core::sim_seam::mono_instant(),
            owner: owner.clone(),
            pending: Some(token),
            #[cfg(all(feature = "gateway", feature = "tls"))]
            call: Some(Arc::clone(&call)),
        }),
    });
    let token = match claimed {
        // `Updated`: a cancelled record replaced by the re-send's reservation.
        papaya::Compute::Inserted(..) | papaya::Compute::Updated { .. } => Some(token),
        papaya::Compute::Aborted(Ok(())) => None,
        papaya::Compute::Aborted(Err(why)) => return Err(why),
        _ => return Err(Unclaimable::Foreign),
    };
    Ok(TaskReservation {
        tasks: Arc::clone(&state.tasks),
        id: task_id.to_string(),
        context_id: context_id.to_string(),
        generation,
        owner: owner.clone(),
        #[cfg(all(feature = "gateway", feature = "tls"))]
        call: token.map(|_| call),
        token,
    })
}

/// Why a send could not claim its task id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unclaimable {
    /// Another identity owns it (or an anonymous caller's, which no one can name).
    Foreign,
    /// It is a task a 0.3 or 1.0 method created, which is never re-sent.
    NotResendable,
    /// A pre-0.2 re-send of a task whose first send is still in flight: answered the pending task, nothing dispatched.
    InFlight,
}

impl Unclaimable {
    fn refusal(self, id: Option<Value>) -> Value {
        match self {
            Unclaimable::Foreign => not_the_creator(id),
            Unclaimable::NotResendable => jsonrpc_error(
                id,
                -32004,
                "this task was created by message/send or SendMessage and is its own message's: send a new message instead",
            ),
            Unclaimable::InFlight => jsonrpc_error(id, -32004, "this task's send is still in flight: tasks/get it, or tasks/cancel it"),
        }
    }
}

/// The identity a task is owned by: the resolved principal, or `None` for an anonymous caller (and
/// for a handler reached without the auth layer, as in a bare-router unit test).
fn task_owner(caller: Option<&ResolvedPrincipal>) -> Option<String> {
    caller.filter(|c| c.principal != gateway_caller::PRINCIPAL_ANONYMOUS).map(|c| c.principal.clone())
}

/// The refusal `tasks/get`, `tasks/cancel` and a re-send under an existing id answer anyone but the
/// identity that created the task — the code the federated branch already uses for the same rule.
fn not_the_creator(id: Option<Value>) -> Value {
    jsonrpc_error(
        id,
        -32004,
        "a task is read (tasks/get, GetTask), cancelled (tasks/cancel, CancelTask) or re-sent under its id only by the identity that created it; an anonymous task is answered only on the response that created it",
    )
}


// ── Router context ────────────────────────────────────────────────────────────

#[derive(Clone)]
pub(crate) struct A2aState {
    pub task_ctx: Arc<TaskCtx>,
    pub tasks:    Arc<papaya::HashMap<String, A2aTask>>,
}

// ── Public constructor ────────────────────────────────────────────────────────

/// Spawns a background task that evicts A2A tasks older than 5 minutes, until the agent shuts
/// down. Call this once after creating the shared `tasks` map. It ran forever before row B
/// (post-360 hardening), holding the task map of a stopped agent.
pub(crate) fn spawn_cleanup(
    tasks: Arc<papaya::HashMap<String, A2aTask>>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        // Through the timer seam (item 6). Tokio's default missed-tick behaviour, as before.
        let mut interval = mycelium_core::sim_seam::interval_ms(
            "a2a/sweep",
            60_000,
            tokio::time::MissedTickBehavior::Burst,
        );
        loop {
            tokio::select! { biased;
                _ = shutdown.wait_for(|v| *v) => break,
                _ = interval.tick() => {}
            }
            evict_stale_tasks(&tasks, Instant::now());
        }
    });
}

const A2A_TASK_TTL: Duration = Duration::from_secs(300);

/// One eviction sweep over `tasks`: removes entries older than
/// [`A2A_TASK_TTL`] as of `now`. The removal is a conditional `compute`:
/// a status update can re-insert a task id with a fresh `created_at`
/// between collect and removal, and an unconditional `remove()` would evict
/// the live task — clients polling it would get NotFound (M2 Run-18 sweep
/// finding, same family as the tombstone-GC conditional remove).
fn evict_stale_tasks(tasks: &papaya::HashMap<String, A2aTask>, now: Instant) {
    let to_remove: Vec<String> = tasks.pin().iter()
        .filter(|(_, v)| now.duration_since(v.created_at) > A2A_TASK_TTL)
        .map(|(k, _)| k.clone().to_string())
        .collect();
    let guard = tasks.pin();
    for k in to_remove {
        guard.compute(k, |existing| match existing {
            Some((_, v)) if now.duration_since(v.created_at) > A2A_TASK_TTL =>
                papaya::Operation::Remove,
            _ => papaya::Operation::Abort(()),
        });
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────────

fn new_task_id(hlc: &crate::hlc::Hlc) -> String {
    format!("{:016x}-{:016x}", hlc.tick(), fastrand::u64(1..))
}

fn text_from_message(msg: &Value) -> String {
    msg.get("parts")
        .and_then(|p| p.as_array())
        .and_then(|arr| arr.first())
        .and_then(|part| part.get("text"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string()
}

fn completed_task(id: String, reply: Bytes) -> Task {
    let text = String::from_utf8_lossy(&reply).into_owned();
    Task {
        id,
        status:    TaskStatus { state: "completed".into() },
        artifacts: vec![Artifact { parts: vec![Part::Text { text }] }],
    }
}

fn jsonrpc_error(id: Option<Value>, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    })
}

/// A JSON-RPC error carrying a machine-readable `data` block.
///
/// Used for AE refusals, which a caller has to be able to *act on* differently: a denial and an
/// authority that was never established call for opposite responses, and neither is legible from a
/// prose message without parsing English.
///
/// Its call sites are the AE preflight's refusal branch (`gateway` + `tls`) and the client-signature door's refusal
/// (identity-and-lifecycle I1), which runs in every `a2a` build — so it is not gated further (CI's Demo smoke builds
/// `a2a` without `tls`).
fn jsonrpc_error_with_data(
    id: Option<Value>,
    code: i32,
    message: &str,
    data: Value,
) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message, "data": data }
    })
}

fn jsonrpc_ok(id: Option<Value>, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Resolves the first node for `skill_id` ("ns/name") from the live cap/ KV prefix, or says why not.
fn resolve_skill(ctx: &TaskCtx, skill_id: &str) -> Result<crate::node_id::NodeId, Unresolved> {
    let unresolved = |why: String| Unresolved { why, passed_over: 0 };
    let Some((ns, name)) = skill_id.split_once('/') else { return Err(unresolved("skill not found".into())) };
    if let Some(why) = not_an_a2a_skill(&ctx.kv_state, ns, name) {
        return Err(unresolved(why));
    }
    let filter = CapFilter::new(ns, name);
    let providers = resolve_providers(ctx, &filter);
    // #802: a provider whose caller-context marker this gateway does not yet hold is not yet one it sends to; with none
    // left the skill is answered as one nobody advertises (with `data.reason` `provider_not_promised` when one was
    // passed over).
    let chosen = gateway_caller::first_sendable(ctx, gateway_caller::PassedOverDoor::SkillInvoke, providers.into_iter().map(|(n, _)| n));
    chosen.node.ok_or(Unresolved { why: "skill not found".into(), passed_over: chosen.passed_over })
}

/// Why `/a2a` resolved no provider for a skill: the sentence it answers, and how many providers it passed over for want
/// of their caller-context marker (#802's review, M2).
#[derive(Debug)]
struct Unresolved {
    why: String,
    passed_over: usize,
}

impl Unresolved {
    /// The additive `data` of the answer, when a provider was passed over.
    fn data(&self) -> Option<Value> {
        (self.passed_over > 0).then(|| json!({ "reason": gateway_caller::PROVIDER_NOT_PROMISED, "passed_over": self.passed_over }))
    }
}

/// The providers `tasks/send` may route to: every *fresh* advertisement matching `filter` — the
/// capability resolver's reading, so a crashed provider's ad, never tombstoned, is skipped once it is
/// older than three refresh intervals (rule `kv.expiry`; the review of #730), and an advertiser the
/// capability-authorization policy does not admit is routed around (ER35 PR B).
fn resolve_providers(
    ctx:    &TaskCtx,
    filter: &CapFilter,
) -> Vec<(crate::node_id::NodeId, crate::capability::Capability)> {
    super::capability_ops::resolve_filter_against_kv(ctx, filter, super::capability_ops::Door::Caller)
}

/// Builds a human/LLM-readable description for a skill from its gossiped
/// input schema (`skills/{ns}/{name}/{node}/input`, published by SkillRunner).
/// Tool-calling frameworks read the card's `description` to decide how to
/// invoke a skill — an empty description left LangChain agents passing plain
/// text to skills that require a JSON object (observed live: the orchestrator
/// rejected `"CRDTs"` with a JSON parse error and the agent silently fell
/// back to answering from its own weights).
fn skill_input_description(kv: &crate::store::KvState, skill_id: &str) -> (String, Option<Value>) {
    let prefix = format!("skills/{skill_id}/");
    for (key, bytes) in scan_kv_prefix(kv, &prefix) {
        if !key.ends_with("/input") { continue; }
        let Ok(schema) = serde_json::from_slice::<Value>(&bytes) else { continue };
        let required: Vec<&str> = schema.get("required")
            .and_then(|r| r.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let props = schema.get("properties").and_then(|p| p.as_object());
        let mut fields: Vec<String> = Vec::new();
        if let Some(props) = props {
            for (name, spec) in props {
                let ty   = spec.get("type").and_then(|t| t.as_str()).unwrap_or("any");
                let desc = spec.get("description").and_then(|d| d.as_str()).unwrap_or("");
                let req  = if required.contains(&name.as_str()) { "required" } else { "optional" };
                if desc.is_empty() {
                    fields.push(format!("{name} ({ty}, {req})"));
                } else {
                    fields.push(format!("{name} ({ty}, {req}): {desc}"));
                }
            }
        }
        let text = if fields.is_empty() {
            format!("Mycelium mesh skill {skill_id}. Input: a JSON object.")
        } else {
            format!(
                "Mycelium mesh skill {skill_id}. Input MUST be a JSON object with: {}.",
                fields.join("; "),
            )
        };
        return (text, Some(schema));
    }
    (String::new(), None)
}

// ── Handlers ──────────────────────────────────────────────────────────────────

/// Whether an advertised capability is the fleet's plumbing rather than a skill an agent can be asked
/// for — [`crate::capability::is_plumbing_capability`], the one list (a provisioning tier, a shed mark, model
/// metadata, the librarian, the reason blob cache, a companion's election and role marks): each serves its own
/// RPC or none, never `skill.invoke`, so the agent card does not list it. A new kind of plumbing capability is
/// added there, where the provisioner also reads it.
pub fn is_infrastructure_capability(ns: &str, name: &str) -> bool {
    crate::capability::is_plumbing_capability(ns, name)
}

/// Why `/a2a` cannot call `{ns}/{name}`, or `None` when it can. `/a2a` sends `skill.invoke`; plumbing answers
/// none, and a prompt skill (`register_prompt_skill`, with its template at `prompts/{ns}/{name}`) answers
/// `llm.invoke`, which is reached through `POST /gateway/llm/call` under `llm:invoke` — routing it here
/// would let an A2A caller reach a model without that scope. The card and `tasks/send` both use this, so
/// the card lists exactly what `tasks/send` will call.
fn not_an_a2a_skill(kv: &crate::store::KvState, ns: &str, name: &str) -> Option<String> {
    if is_infrastructure_capability(ns, name) {
        return Some("skill not found".into());
    }
    // A pair that cannot name a prompt skill has no template to find.
    let prompt_key = super::helpers::prompt_kv_key(ns, name)?;
    if kv.store.pin().get(prompt_key.as_str()).and_then(|e| e.data.clone()).is_some_and(|b| !b.is_empty()) {
        return Some(format!("{ns}/{name} is a prompt skill: call it through POST /gateway/llm/call (llm:invoke)"));
    }
    None
}

/// The skill ids an agent card lists: every *freshly* advertised capability that is not
/// infrastructure, once — a skill whose only providers have crashed leaves the card when their ads
/// go stale, as it stops resolving for `tasks/send` (rule `kv.expiry`; the review of #730).
pub(super) fn card_skill_ids(ctx: &TaskCtx) -> std::collections::HashSet<String> {
    let kv = &ctx.kv_state;
    let mut skill_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    // A provider the capability-authorization policy refuses is not one `tasks/send` routes to, so the card does not
    // offer its skill either (ER35 PR B, as #802 filters by the provider marker). Read in the background: silent.
    let authz = super::capability_ops::AuthzRead::new(ctx, super::capability_ops::Door::Background);
    for (node_id, ns, name, cap) in super::capability_ops::scan_fresh_caps(kv) {
        if not_an_a2a_skill(kv, &ns, &name).is_some() { continue; }
        if !authz.admits(&node_id, &cap) { continue; }
        // #802: as `tasks/send` resolves it — a skill whose providers have not been seen to promise the caller context
        // is not yet one this gateway can send, so the card does not offer it.
        if !gateway_caller::gateway_sends_to(ctx, &node_id) { continue; }
        skill_ids.insert(format!("{}/{}", ns, name));
    }
    skill_ids
}

/// The URL an A2A client reaches this node's `/a2a` at: the gateway's scheme (`https` under
/// `gateway_tls`), the advertised host and port, and `/a2a`. It used to be the node's **gossip**
/// address with no path, which an A2A client following the card could not use (plan row N).
///
/// The host is `http_addr` when the gateway binds one address. A gateway bound to every interface
/// (`0.0.0.0`, `::`) is advertised at the node's own address, the one its peers already reach it by.
fn a2a_endpoint_url(ctx: &TaskCtx) -> String {
    let cfg = &ctx.config;
    let scheme = if cfg.gateway_tls.is_some() { "https" } else { "http" };
    let node_ip = ctx.node_id.to_socket_addr().ip();
    let ip = match cfg.http_addr.parse::<std::net::IpAddr>() {
        Ok(ip) if !ip.is_unspecified() => ip,
        _ => node_ip,
    };
    let host = match ip {
        std::net::IpAddr::V6(v6) => format!("[{v6}]"),
        std::net::IpAddr::V4(v4) => v4.to_string(),
    };
    let port = cfg.http_port.unwrap_or_else(|| ctx.node_id.to_socket_addr().port());
    format!("{scheme}://{host}:{port}/a2a")
}

async fn agent_card_handler(State(state): State<A2aState>) -> impl IntoResponse {
    let kv = &state.task_ctx.kv_state;
    let skill_ids = card_skill_ids(&state.task_ctx);
    let skills: Vec<AgentSkill> = skill_ids.into_iter().map(|id| {
        let (description, input_schema) = skill_input_description(kv, &id);
        let tags = id.split_once('/').map(|(ns, _)| vec![ns.to_string()]).unwrap_or_default();
        AgentSkill { name: id.clone(), id, description, input_schema, tags }
    }).collect();

    let node_addr = state.task_ctx.node_id.to_string();
    let endpoint = a2a_endpoint_url(&state.task_ctx);
    let routing = match state.task_ctx.a2a_default_skill.get() {
        Some(default) => format!(
            "A message names its skill (\"ns/name\", one of the skills below) in metadata.skillId, the message's \
             or the request's; a message that names none goes to {default}."
        ),
        None => "A message names its skill (\"ns/name\", one of the skills below) in metadata.skillId, the \
                 message's or the request's; one that names none is refused."
            .to_string(),
    };
    let card = AgentCard {
        name:         format!("Mycelium/{}", node_addr),
        description:  format!(
            "Mycelium node {node_addr}: the skills its mesh advertises. {routing} A skill reads the first part \
             of the message, text or data. Each message is its own task."
        ),
        supported_interfaces: PROTOCOL_VERSIONS
            .iter()
            .map(|v| AgentInterface { url: endpoint.clone(), protocol_binding: "JSONRPC", protocol_version: v })
            .collect(),
        url:          endpoint,
        version:      "1.0.0".into(),
        capabilities: A2aCapabilities { streaming: true },
        default_input_modes: vec!["text/plain", "application/json"],
        default_output_modes: vec!["text/plain"],
        skills,
    };
    Json(card)
}

/// How long a send waits for its provider.
const SEND_TIMEOUT: Duration = Duration::from_secs(120);

/// **Test-only:** a node's own [`SEND_TIMEOUT`], in milliseconds, keyed by its id.
#[cfg(test)]
pub(crate) static TEST_SEND_TIMEOUT_MS: std::sync::LazyLock<papaya::HashMap<String, u64>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// The send's timeout at this node.
fn send_timeout(_ctx: &TaskCtx) -> Duration {
    #[cfg(test)]
    if let Some(ms) = TEST_SEND_TIMEOUT_MS.pin().get(&_ctx.node_id.to_string()) {
        return Duration::from_millis(*ms);
    }
    SEND_TIMEOUT
}

/// **The one send** (plan row N): `tasks/send`, `message/send` and `SendMessage` each parse their
/// request into a [`SendRequest`] and come here, so every generation runs the same doors in the same
/// order — the federation edge, the task reservation, skill resolution, the action evaluator, the
/// presented mandate travelling to the provider, the evidence record. `Ok` is the completed task, its
/// reservation spent; `Err` is the JSON-RPC error to answer.
///
/// `raw` is the request body **exactly as it arrived**, before parsing. A federated credential may
/// bind it (item 2 row 11), and that binding is worth nothing if it is checked against a
/// re-serialisation: two encodings of the same JSON are the same request and different bytes.
async fn dispatch_send(
    state:  &A2aState,
    caller: Option<&ResolvedPrincipal>,
    #[cfg(feature = "tls")]
    federated: Option<&super::federation_http::FederatedIdentity>,
    id:     Option<Value>,
    req:    &SendRequest,
    #[cfg_attr(not(feature = "tls"), allow(unused_variables))]
    raw:    &[u8],
) -> Result<Task, Value> {
    let skill_id = req.skill_id.as_str();
    let params = &req.meta;

    // Item 2 PR 8: a federated caller was authenticated at the auth layer; the export it named is
    // authorised here, now that the body has said which skill it is asking for. The credential
    // binds *what*, not only *who* — a credential for one export refused for another (PR 4).
    // The partner's slot at this gateway, held for the dispatch and released on drop — on the
    // reply, on a refusal further in, or on an unwind. `None` for a call that is not federated.
    #[cfg(feature = "tls")]
    let mut _slot: Option<crate::federation::edge::PartnerSlot> = None;
    #[cfg(feature = "tls")]
    let mut _claim: Option<crate::federation::edge::ReplayClaim> = None;
    #[cfg(feature = "tls")]
    if let Some(federated) = federated {
        let Some(edge) = state.task_ctx.federation_edge.get() else {
            return Err(jsonrpc_error(id, -32003, "federation is not enabled at this gateway"));
        };
        // Authorised, then claimed as served (#695's review): a second presentation of the same
        // signed bytes is a replay and repeats nothing. After authority, so only a credential that
        // verified enters the window; before capacity, so a replay never holds a slot. One clock
        // read for both. Any answer spends the credential: spent as served at the dispatch, or —
        // dropped before it by a refusal — as refused, which a second presentation is told
        // (`already_answered`, -32003, not counted as a replay). -32003 for a replay, which has no
        // benign reading; -32004 for *cannot rule one out*, which a fresh credential resolves, as
        // it does a capacity refusal. A retry is a fresh credential.
        let now = crate::federation::edge::now_ms();
        let accepted = match edge.authorize_and_claim(&federated.presented, skill_id, raw, now) {
            Ok((accepted, claim)) => {
                _claim = Some(claim);
                accepted
            }
            Err(refusal) => {
                let code = if matches!(refusal, crate::federation::call::CallRefusal::ReplayUndecidable { .. }) { -32004 } else { -32003 };
                let message = format!("federated call refused: {refusal}");
                // Named, since these speak of an earlier copy of the call, which may have run.
                let reason = match refusal {
                    crate::federation::call::CallRefusal::Replayed { .. } => "replayed",
                    crate::federation::call::CallRefusal::ReplayUndecidable { .. } => "replay_undecidable",
                    crate::federation::call::CallRefusal::AlreadyAnswered { .. } => "already_answered",
                    _ => return Err(jsonrpc_error(id, code, &message)),
                };
                return Err(jsonrpc_error_with_data(id, code, &message, json!({ "reason": reason })));
            }
        };
        // Capacity is asked **after** authority, so a partner we would refuse on authority cannot
        // occupy a slot belonging to one we would admit. Its own code: a capacity refusal is
        // transient and a retry resolves it, while -32003 says go and talk to your operator.
        match edge.admit(&accepted.origin_domain) {
            Ok(slot) => _slot = Some(slot),
            Err(refusal) => return Err(jsonrpc_error(id, -32004, &format!("federated call refused: {refusal}"))),
        }
    }
    // The id is claimed **after** the federation authorisation (#587 F6: an unauthorised partner
    // learns nothing about which ids exist) and **before** the dispatch (F5: two senders racing one
    // new id cannot both run). An id another identity owns is refused here, before anything is sent.
    let reservation = match reserve_task(state, &req.task_id, &req.context_id, req.generation, &task_owner(caller)) {
        Ok(reservation) => reservation,
        // The idempotent re-send: the task as it stands, and no second call.
        Err(Unclaimable::InFlight) => {
            return match state.tasks.pin().get(&req.task_id) {
                Some(entry) => Ok(entry.task.clone()),
                None => Err(jsonrpc_error(id, -32001, "task not found")),
            };
        }
        Err(why) => return Err(why.refusal(id)),
    };
    // Every way the send ends from here is settled against the task's record (ER26), so its sender is answered what
    // `tasks/get` and `tasks/cancel` say: a cancel that won makes it `canceled`, whatever the dispatch answered.
    let outcome: Result<Task, Value> = async {
        let id = id.clone();
        let text = req.text.clone();

        let target = match resolve_skill(&state.task_ctx, skill_id) {
            Ok(target) => target,
            Err(u) => {
                let code = unresolved_skill_code(req.generation);
                return Err(match u.data() {
                    Some(data) => jsonrpc_error_with_data(id, code, &u.why, data),
                    None => jsonrpc_error(id, code, &u.why),
                });
            }
        };

        // Generous: A2A skills are frequently multi-step LLM pipelines
        // (orchestrator → researcher → writer takes ~90 s on local Ollama);
        // a 30 s cap made every such composition fail with -32603 while the
        // pipeline was still working. Clients enforce their own HTTP timeouts.
        let timeout = send_timeout(&state.task_ctx);
        // Identity-and-lifecycle I1: the client's own signature, carried to the provider, which checks it.
        let client_signed = match super::client_sig::at_door(&state.task_ctx, caller.map(|c| c.principal()), params, "skill.invoke") {
            super::client_sig::AtDoor::Proceed(signed) => signed,
            super::client_sig::AtDoor::Refuse { reason, message } => {
                return Err(jsonrpc_error_with_data(id, -32602, &message, json!({ "reason": reason })));
            }
        };
        // Checked before the preflight claims a grant's use, as at `/mcp` (#744's review); `cn` stays the provider's.
        #[cfg(feature = "tls")]
        if let Some(signed) = &client_signed
            && let Err(r) = super::client_sig::check_at_door(&state.task_ctx, caller.map(|c| c.principal()), Ok(super::client_sig::door_binding_a2a(skill_id, &req.text)), signed)
        {
            return Err(jsonrpc_error_with_data(id, -32602, &format!("the client's signature on this call was refused: {}", r.code()), json!({ "reason": r.code() })));
        }
        // AE slice: the same evaluator preflight the MCP edge runs. `/a2a` is the *other* route a
        // foreign agent acts through, so leaving it unguarded would mean the enforcement point could be
        // walked around by choosing a different door — and the evidence would still have said
        // `coverage.complete: false`, truthfully, while the remit went unenforced.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let preflight = super::http::ae_preflight(
            &state.task_ctx,
            caller,
            "skill.invoke",
            &format!("skill:{skill_id}@{target}"),
            &json!({ "text": text }),
            params,
            super::http::ENFORCEMENT_POINT_A2A,
        )
        .await;
        #[cfg(all(feature = "gateway", feature = "tls"))]
        if let super::http::Preflight::Refuse(refusal) = &preflight {
            // The same body `/mcp` sends. A partner domain calling across the federation edge gets the
            // machine-readable reason and the policy revision, not only a number and a sentence.
            return Err(jsonrpc_error_with_data(
                id,
                refusal.json_rpc_code(),
                &refusal.to_string(),
                refusal.error_data(),
            ));
        }

        // Item 7: the skill provider is told who called (the resolved bearer principal, or
        // `anonymous`), never just "the gateway node".
        // Closure plan C2/C3: the presented mandate, and the resource it is presented for, travel to the
        // provider, which verifies them itself.
        let resource_claim = format!("skill:{skill_id}@{target}");
        // Dispatched from here on: the credential stays served whatever the provider answers.
        #[cfg(feature = "tls")]
        if let Some(claim) = _claim.take() {
            claim.spend();
        }
        let dispatch = gateway_caller::gateway_rpc_call_with_mandate(
            &state.task_ctx, caller, target,
            "skill.invoke".into(), Bytes::from(text.into_bytes()), timeout, gateway_caller::presented_mandate(params),
            Some(&resource_claim),
            client_signed.as_ref(),
        );
        // I4, PR 3: scoped with the task's call handle, so `tasks/cancel` can revoke the term this dispatch mints.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let dispatched = match reservation.call() {
            Some(sink) => super::call_cancel::CALL_SINK.scope(sink, dispatch).await,
            None => dispatch.await,
        };
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        let dispatched = dispatch.await;
        // The gateway's own refusal before it sent anything (a failed exchange, an envelope too large, a provider without
        // the caller context) ran nothing: a grant's use claimed above is given back (#760's confirm round). A reply is the
        // skill's raw bytes, which the node did not author, so only an `Err` releases here.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        if dispatched.is_err()
            && let Some(reason) = super::http::release_grant_claim_after(&state.task_ctx, &preflight, &dispatched).await
        {
            tracing::debug!(skill = %skill_id, reason, "refused before sending: the grant's use at this door is released");
        }

        // A timeout is *unknown*, never a negative — a long-running skill may well have completed.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        {
            super::http::ae_record_execution(&state.task_ctx, &preflight, observed_of_skill(&dispatched)).await;
        }

        match dispatched {
            Ok(reply) if let Some((reason, message, cause)) = provider_refusal(&reply) => {
                warn!("A2A send refused by the provider for skill {}: {message}", skill_id);
                Err(jsonrpc_error_with_data(id, -32003, &provider_said(&reason, &message), reason_and_cause(reason, cause)))
            }
            Ok(reply) => Ok(completed_task(req.task_id.clone(), reply)),
            Err(GatewayDispatchError::Rpc(e)) => {
                warn!("A2A send rpc_call failed for skill {}: {:?}", skill_id, e);
                Err(jsonrpc_error(id, -32603, "rpc call failed"))
            }
            Err(e) => {
                warn!("A2A send refused for skill {}: {e}", skill_id);
                Err(jsonrpc_error(id, e.json_rpc_code(), &e.to_string()))
            }
        }
    }
    .await;
    match outcome {
        Ok(task) => match reservation.settle(SendEnd::Answer(task)).await {
            Settled::Completed(task) | Settled::Canceled(task) => Ok(task),
            Settled::Undecided => Err(jsonrpc_error(id, -32603, UNDECIDED)),
            // Not produced for an answer; kept total.
            Settled::Failed => Err(jsonrpc_error(id, -32603, "rpc call failed")),
        },
        Err(error) => match reservation.settle(SendEnd::of_error(error["error"]["data"]["reason"].as_str())).await {
            Settled::Canceled(task) => Ok(task),
            Settled::Undecided => Err(jsonrpc_error(id, -32603, UNDECIDED)),
            Settled::Completed(_) | Settled::Failed => Err(error),
        },
    }
}

/// How a send's dispatch ended, for [`TaskReservation::settle`].
pub(crate) enum SendEnd {
    /// The skill's answer.
    Answer(Task),
    /// The provider answered `cancelled`: the call's authority lapsed while it ran.
    Cancelled,
    /// Refused, or not answered.
    Failed,
}

impl SendEnd {
    /// The end of a send that is answered an error, by the error's reason.
    fn of_error(reason: Option<&str>) -> Self {
        if reason == Some("cancelled") { Self::Cancelled } else { Self::Failed }
    }
}

/// What this gateway observed of a skill's dispatch: the mapping the MCP edge uses, and for a reply that is the provider's
/// refusal `Failed`, as no effect ran — or `Unknown` where the call lost its
/// authority while it ran (`cancelled`): some or all of the work may have been done.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn observed_of_skill(dispatched: &Result<Bytes, GatewayDispatchError>) -> super::action_evaluator::Execution {
    use super::action_evaluator::Execution;
    match dispatched.as_ref().ok().and_then(|reply| provider_refusal(reply)) {
        Some((reason, ..)) if reason == "cancelled" => Execution::Unknown,
        Some(_) => Execution::Failed,
        None => super::http::observed_execution(dispatched),
    }
}

/// The sentence for a provider's refusal, or for a call it withdrew while it ran: whether the work stopped, it does not say.
fn provider_said(reason: &str, message: &str) -> String {
    let did = if reason == "cancelled" { "withdrew the call while it ran" } else { "refused the call" };
    format!("the provider {did}: {message}")
}

/// **The provider refused, and said so** (#745's review, O4): the provider's refusal bodies — a caller-context refusal
/// at its receive boundary and a provider-enforcement refusal — are a JSON object with a string `error` and a string
/// `reason`. A skill's reply is its raw output, unframed, so the shape is the only signal: a skill whose output is
/// exactly such an object is read as refused, whatever it did before it answered (stated). `/mcp` reads a JSON-RPC `error` instead (`reply_reports_failure`).
/// Its reason, its sentence, and `data.cause`: why it did not take the call's own mandate.
fn provider_refusal(reply: &[u8]) -> Option<(String, String, Option<String>)> {
    let v: Value = serde_json::from_slice(reply).ok()?;
    let message = v.get("error")?.as_str()?;
    // The node's two refusal bodies exactly (#745's confirm round): `rpc_rx`'s caller-context refusal, and the
    // provider-enforcement refusal (`ProviderRefusal::rpc_body`: `error`, `reason` and `data`, nothing else).
    let caller_context = message.starts_with("caller context refused") && v.as_object().is_some_and(|o| o.len() == 2);
    let provider_enforcement = v.get("data").is_some() && v.as_object().is_some_and(|o| o.len() == 3);
    (caller_context || provider_enforcement).then(|| {
        let cause = v["data"]["cause"].as_str().map(str::to_string);
        Some((v.get("reason")?.as_str()?.to_string(), message.to_string(), cause))
    }).flatten()
}

/// The `data` of a provider's refusal at this door.
fn reason_and_cause(reason: String, cause: Option<String>) -> Value {
    let mut data = json!({ "reason": reason });
    if let Some(cause) = cause {
        data["cause"] = json!(cause);
    }
    data
}

/// The code a send answers for a skill it cannot resolve: `-32001` before 0.3, as it always has been;
/// `-32602` (invalid params) after, because 0.3 and 1.0 give `-32001` to *task* not found and a
/// client would read it as that.
fn unresolved_skill_code(generation: Generation) -> i32 {
    match generation {
        Generation::Legacy => -32001,
        Generation::V03 | Generation::V10 => -32602,
    }
}

/// A send in any generation, answered in its shapes.
async fn handle_send(
    state:  &A2aState,
    caller: Option<&ResolvedPrincipal>,
    #[cfg(feature = "tls")]
    federated: Option<&super::federation_http::FederatedIdentity>,
    id:     Option<Value>,
    req:    &SendRequest,
    raw:    &[u8],
) -> Value {
    match dispatch_send(
        state,
        caller,
        #[cfg(feature = "tls")]
        federated,
        id.clone(),
        req,
        raw,
    )
    .await
    {
        Ok(task) => jsonrpc_ok(id, render_send_result(&task, &req.context_id, req.generation)),
        Err(error) => error,
    }
}


/// `tasks/get` / `GetTask`: the task, **to the identity that created it**. Anyone else — another
/// principal, or an anonymous caller, who has no identity to match — is refused `-32004` naming the
/// rule. `asked` is the generation of the method (`GetTask` is 1.0); `None` for `tasks/get`, which
/// pre-0.2 and 0.3 share, so the task answers in the shapes of the generation that created it.
fn handle_tasks_get(
    state:  &A2aState,
    caller: Option<&ResolvedPrincipal>,
    id:     Option<Value>,
    params: &Value,
    asked:  Option<Generation>,
) -> Value {
    let task_id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let owner = task_owner(caller);
    match state.tasks.pin().get(task_id) {
        Some(entry) if owner.is_some() && entry.owner == owner => {
            jsonrpc_ok(id, render_task(&entry.task, &entry.context_id, asked.unwrap_or(entry.generation)))
        }
        Some(_) => not_the_creator(id),
        None    => jsonrpc_error(id, -32001, "task not found"),
    }
}

/// Record a send's answer parked while its cancel ran as the task's completion (#821's review, F1): the call completed
/// on its own, so its result stays readable. Only over the pending entry: one already replaced or removed is left.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn record_parked_completion(state: &A2aState, task_id: &str, parked: Task) {
    let now = mycelium_core::sim_seam::mono_instant();
    // Retry-safe: each attempt builds its value from its own input and the parked answer, which it only clones.
    state.tasks.pin().compute(task_id.to_string(), |existing| match existing {
        Some((_, t)) if t.pending.is_some() => papaya::Operation::Insert(A2aTask {
            task: parked.clone(),
            context_id: t.context_id.clone(),
            generation: t.generation,
            created_at: now,
            owner: t.owner.clone(),
            pending: None,
            call: None,
        }),
        _ => papaya::Operation::Abort(()),
    });
}

/// The bound on a cancel's answer (§9 O17), counted from now.
fn cancel_bound(state: &A2aState) -> mycelium_core::sim_seam::Deadline {
    #[cfg(all(feature = "gateway", feature = "tls"))]
    let ms = super::call_cancel::cancel_answer_bound_ms(&state.task_ctx);
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    let ms = state.task_ctx.config.cancel_answer_timeout_ms;
    mycelium_core::sim_seam::deadline_ms("authority/cancel-answer-bound", ms)
}

/// [`handle_tasks_cancel_from`], its bound counted from now: the tests' entry (the door passes its request's arrival).
#[cfg(test)]
async fn handle_tasks_cancel(
    state:  &A2aState,
    caller: Option<&ResolvedPrincipal>,
    id:     Option<Value>,
    params: &Value,
    asked:  Option<Generation>,
) -> Value {
    handle_tasks_cancel_from(state, caller, id, params, asked, cancel_bound(state)).await
}

/// `tasks/cancel` / `CancelTask`: the same owner rule as `tasks/get`, checked before the task's state,
/// and the same `asked`.
///
/// **It revokes before it records `canceled`** (identity-and-lifecycle I4, PR 3). A pending task whose send this
/// gateway minted a `call:` mandate for has that term revoked: the revocation is forwarded to the provider on a task of
/// its own at once (§9 O10) and recorded on disk, so `canceled` is answered only once the gateway has recorded it; a
/// cancel that arrives before the mint is caught by the dispatch, which sends nothing.
///
/// **The answer is bounded** (§9 O17): the write and the decision run on a task of their own ([`decide_cancel`]), never
/// dropped, and the request waits for them no longer than `cancel_answer_timeout_ms` (default 5 s) from its arrival —
/// the durable write and, where a send is parked, the wait for the forward's answer together. Past the bound it is
/// answered a JSON-RPC **result**: the task as it stands, never `canceled`, marked `metadata.mycelium.cancel =
/// "delivery_unknown"` ([`answer_delivery_unknown`]). A repeat cancel of the task joins the write in flight and starts none
/// of its own, bounded from its own arrival; once the write has settled it answers the final state. A repeat after a
/// `NotDurable` starts a fresh write. The answer says
/// what this gateway did (the task is `canceled` here, its call revoked) and never that the provider stopped: that is
/// the provider's to say, in the cancel receipt (`GET /stats` `call_cancel_receipts`). A revoke the disk refuses is
/// answered `-32603` and the task is kept, so the caller can cancel again — **the forward was sent all the same**,
/// so the call may already have stopped; the error says the cancel is held in memory only. Kept, it reads as it last
/// stood (`submitted` or `working`) in `tasks/get` until `A2A_TASK_TTL` (300 s) removes it, and its send is answered
/// the same `-32603`.
///
/// **One reading of the task** (engineering review ER26): the task's record becomes `canceled` and stays — `tasks/get`
/// reads `canceled`, a second cancel answers `canceled` again, and `A2A_TASK_TTL` removes it like any other — and every
/// answer about the task is read from the record: this cancel's own (`answer_from_record`, so two concurrent cancels
/// agree), and the task's send, unary or streamed, which waits until no cancel of its call is deciding
/// ([`TaskReservation::settle`]) and is answered exactly what the record then says — `canceled`, `completed` with the
/// recorded result, or, where the record is still pending, this cancel's `-32603`, never a terminal state.
///
/// **`canceled` never says that the work did not complete.** It says that the cancel is recorded and that the caller gets no result.
/// Two cases lead to it:
/// - **The skill still runs when the revocation is recorded**: `canceled` at once, whatever the provider answers the forward, since waiting
///   for that answer would cost each cancel up to 6 s. The skill may run on, or finish.
/// - **The send ended first**, with an answer or with the provider's `cancelled`: the next paragraph.
///
/// **A send that answers while the cancel is being recorded** (#821's review, F1, and its confirm round) is decided
/// by what the provider answered the forward, three ways: `Stopped` — the answer was the stop's, and the task is
/// cancelled (or kept, if the disk refused); `NotRunning` — the work ended with no stop of the provider's: the call
/// completed, its result is recorded and readable, its send is answered it, and the cancel answers `-32002` *"task
/// already completed"*. **Only a first forward's `not_running` is read so** (#956): the answer to a cancel repeated
/// after an earlier forward's answer was lost, or to a re-send, may come from a provider that stopped the work and has
/// since evicted the stop's record — the gateway reads it `Forgotten`, as the provider itself now answers such a term.
/// (What is parked cannot say it either: a skill's reply is its own bytes, and the provider's `cancelled` says that the
/// authority lapsed, not that the work stopped.) Anything else, `Forgotten` among them, or no answer in the forward's 5 s and a second — **unknown**: nothing is
/// recorded, the task is kept as it stood for a second cancel, the cancel answers delivery-unknown (the task as it stands,
/// `metadata.mycelium.cancel = "delivery_unknown"`; since #1028's review, M1 — before, `-32603`) and the send `-32603`,
/// neither *canceled* nor *completed* (ER26's round 1: #821's confirm round recorded the answer as the result, which
/// read an unknown outcome as one). An answer that arrives after the cancel recorded `canceled` is discarded: its send
/// is answered `canceled`.
///
/// `bound`: how long the answer may take, counted from the request's arrival at the door's handler (§9 O17).
async fn handle_tasks_cancel_from(
    state:   &A2aState,
    caller:  Option<&ResolvedPrincipal>,
    id:      Option<Value>,
    params:  &Value,
    asked:   Option<Generation>,
    bound:   mycelium_core::sim_seam::Deadline,
) -> Value {
    let task_id = params.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let owner = task_owner(caller);
    #[cfg(all(feature = "gateway", feature = "tls"))]
    take_up_earlier(state, task_id, &owner, asked);
    let render = |generation: Generation, context_id: &str| {
        let canceled = canceled_task(task_id);
        match generation {
            Generation::Legacy => json!({ "id": task_id, "status": { "state": "canceled" } }),
            Generation::V03 | Generation::V10 => render_task(&canceled, context_id, generation),
        }
    };
    let (generation, context_id) = match state.tasks.pin().get(task_id) {
        Some(entry) if owner.is_none() || entry.owner != owner => return not_the_creator(id),
        Some(entry) if entry.task.status.state == "completed" => return jsonrpc_error(id, -32002, "task already completed"),
        // ER26: a cancelled task stays readable as `canceled`, and cancelling it again answers the same.
        Some(entry) if entry.pending.is_none() && entry.task.status.state == "canceled" => {
            return jsonrpc_ok(id, render(asked.unwrap_or(entry.generation), &entry.context_id));
        }
        Some(entry) => (asked.unwrap_or(entry.generation), entry.context_id.clone()),
        None => return jsonrpc_error(id, -32001, "task not found"),
    };
    // Revoked before it is recorded `canceled`: the gateway records the cancel, then the task's record says so.
    // §9 O17: the revocation's durable write and the decision run on a task of their own, which holds the call's
    // `DecidingGuard` (ER26: a send that ends meanwhile waits for it, `TaskReservation::settle`) and drops it last; this
    // request waits for that task up to the bound, counted from its arrival, and answers from the record — or, past the
    // bound, the task as it stands, marked delivery-unknown. A repeat cancel joins the write in flight.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    {
        let call = state.tasks.pin().get(task_id).and_then(|e| e.call.clone());
        if let Some(call) = call {
            let (write, begins) = call.door_write();
            if begins {
                // Taken before the background task sets the flag, so a send that sees the flag sees it.
                let deciding = call.begin_deciding();
                let end = super::call_cancel::DoorWriteEnd::new(Arc::clone(&call), Arc::clone(&write));
                let bg = A2aState { task_ctx: Arc::clone(&state.task_ctx), tasks: Arc::clone(&state.tasks) };
                let task = task_id.to_string();
                state.task_ctx.spawn_task(async move {
                    let pending = decide_cancel(&bg, &call, &task).await;
                    // (iv) after the record is written: the guard, then the write's slot and its waiters.
                    drop(deciding);
                    end.finish(pending);
                });
            } else {
                state.task_ctx.call_issuer.cancel_forwards.door_writes_joined.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            let mut bound = bound;
            return match write.settled_by(&mut bound).await {
                Some(super::call_cancel::DoorSettled::Record(pending)) => answer_from_record(state, task_id, id, generation, &pending, None),
                Some(super::call_cancel::DoorSettled::NotStanding(pending)) => answer_from_record(state, task_id, id, generation, &pending, Some(CANCEL_NOT_STANDING)),
                // Past the bound, or an outcome not known here: the same delivery-unknown result (M1).
                Some(super::call_cancel::DoorSettled::Unknown) | None => answer_delivery_unknown(state, task_id, id, generation),
            };
        }
    }
    #[cfg(not(all(feature = "gateway", feature = "tls")))]
    let _ = bound;
    // Recorded `canceled` unless its send completed meanwhile: a completed task is not cancelled. The record stays
    // (ER26), so `tasks/get` and the send read what this answers; `A2A_TASK_TTL` removes it like any other.
    match record_canceled(state, task_id) {
        Recorded::Completed => jsonrpc_error(id, -32002, "task already completed"),
        // Its send ended without an answer and removed its record before this cancel reached it: there is no task.
        Recorded::Gone => jsonrpc_error(id, -32001, "task not found"),
        Recorded::Canceled => jsonrpc_ok(id, render(generation, &context_id)),
    }
}

/// **A task an earlier process of this gateway sent**, taken up for its creator's cancel: `working`, as the gateway last knew it,
/// with the handle of its call, so the cancel goes the way of any other. Nothing where the table has the id, or the gateway's
/// journal holds no such call of `owner`'s that could still run: then the task is not found, as before. Its result is gone with
/// the earlier process, so `tasks/get` does not take it up.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn take_up_earlier(state: &A2aState, task_id: &str, owner: &Option<String>, asked: Option<Generation>) {
    if state.tasks.pin().contains_key(task_id) {
        return;
    }
    let Some(call) = super::call_cancel::earlier_call(&state.task_ctx, super::call_cancel::DOOR_A2A, owner.as_deref(), [task_id, ""]) else { return };
    let _ = state.tasks.pin().try_insert(task_id.to_string(), A2aTask {
        task: Task { id: task_id.to_string(), status: TaskStatus { state: "working".into() }, artifacts: vec![] },
        context_id: task_id.to_string(),
        generation: asked.unwrap_or(Generation::Legacy),
        created_at: mycelium_core::sim_seam::mono_instant(),
        owner: owner.clone(),
        pending: Some(RESERVATION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
        call: Some(call),
    });
}

/// What [`record_canceled`] found.
enum Recorded {
    /// The record says `canceled`: this cancel's write, or one that won before it.
    Canceled,
    /// The send completed first: a completed task is not cancelled.
    Completed,
    /// There is no record.
    Gone,
}

/// **The task's record becomes `canceled`** unless it holds a completion (ER26: the record stays, so `tasks/get` and
/// the send read it).
fn record_canceled(state: &A2aState, task_id: &str) -> Recorded {
    let now = mycelium_core::sim_seam::mono_instant();
    let tasks = state.tasks.pin();
    let recorded = tasks.compute(task_id.to_string(), |existing| match existing {
        Some((_, t)) if t.task.status.state == "completed" => papaya::Operation::Abort(Some(false)),
        Some((_, t)) if t.pending.is_none() && t.task.status.state == "canceled" => papaya::Operation::Abort(Some(true)),
        // Retry-safe: each attempt builds its value from its own input.
        Some((_, t)) => papaya::Operation::Insert(A2aTask {
            task: canceled_task(task_id),
            context_id: t.context_id.clone(),
            generation: t.generation,
            created_at: now,
            owner: t.owner.clone(),
            pending: None,
            #[cfg(all(feature = "gateway", feature = "tls"))]
            call: None,
        }),
        None => papaya::Operation::Abort(None),
    });
    match recorded {
        papaya::Compute::Aborted(Some(false)) => Recorded::Completed,
        papaya::Compute::Aborted(None) => Recorded::Gone,
        _ => Recorded::Canceled,
    }
}

/// **A cancel's write and decision** (§9 O17: on a task of its own, holding the call's `DecidingGuard`), in order: (i)
/// the revoking checkpoint signed, forwarded at once and written durably — applied to the gateway's KV after its sync
/// ([`cancel_at_door`](super::call_cancel::cancel_at_door)); (ii) a send's answer parked meanwhile decided by the
/// provider's answer to the forward ([`forwarded_class`](super::call_cancel::CallSink::forwarded_class), then
/// [`record_parked_completion`] where the call completed on its own); (iii) the task's record written. Its caller then
/// drops the guard (iv). Returns how it ended: [`DoorSettled::Record`](super::call_cancel::DoorSettled::Record) —
/// every answer read from the record ([`answer_from_record`]), a record still pending answered `-32603` only where the
/// disk refused the write — or [`DoorSettled::Unknown`](super::call_cancel::DoorSettled::Unknown), the outcome not
/// known here, answered delivery-unknown (the lead's decision M1 on #1028's review).
///
/// The parked answer, three ways (#821's review, F1, and its confirm round): `Stopped` — the stop's; `NotRunning` — the
/// work ended with no stop of the provider's, so it completed (a repeated forward's `not_running` already reads
/// `Forgotten`, #956); anything else — unknown, and the task is kept as it stands.
///
/// A call the provider answered `cancelled` is held the same way. That answer says that its authority lapsed and that no result
/// comes, not that the work stopped: a skill that ran to its end after the lapse is answered so too. So it takes `Stopped` to
/// read `canceled`, and there is no completion to record.
#[cfg(all(feature = "gateway", feature = "tls"))]
async fn decide_cancel(state: &A2aState, call: &Arc<super::call_cancel::CallSink>, task_id: &str) -> super::call_cancel::DoorSettled {
    use super::call_cancel::{CancelClass, DoorSettled};
    // ER26's round 2: this cancel reads its own forward's answer, not one an earlier cancel's forward noted. ER26's
    // round 3: where the provider has already answered decisively, no forward is sent again (`cancel_at_door`), and that
    // answer is read. The count is read before the decisive check: a concurrent cancel's decisive answer noted between
    // the two reads then still lies after `noted`, so it is found at once rather than after the forward's 6 s wait.
    let noted = call.forwards_noted();
    let forwards_before = if call.decisive().is_some() { 0 } else { noted };
    let recorded = super::call_cancel::cancel_at_door(&state.task_ctx, call).await;
    #[cfg(test)]
    if super::call_cancel::test_hooks::PANIC_AFTER_WRITE.pin().contains_key(&state.task_ctx.node_id.to_string()) {
        panic!("a planted panic after the cancel's durable write (#1028's review, M1)");
    }
    if let Some(parked) = call.parked().cloned() {
        use super::call_cancel::Parked;
        match (call.forwarded_class(forwards_before, super::call_cancel::CANCEL_FORWARD_TIMEOUT_MS + 1_000).await, parked) {
            (Some(CancelClass::Stopped), _) => {}
            (Some(CancelClass::NotRunning), Parked::Answer(task)) => {
                record_parked_completion(state, task_id, task);
                return DoorSettled::Record("the call's cancel is undecided".into());
            }
            // The provider did not confirm a stop (a lost or forgotten answer): how the call ended is not known here,
            // and the task is kept as it stands — unknown, never the `NotDurable` shape, unless the disk refused too.
            _ if recorded.is_ok() => return DoorSettled::Unknown,
            _ => {}
        }
    }
    // An earlier process's call: nobody here saw how it ended, so the provider's answer says it. `canceled` is what it stopped.
    // Where it had ended by itself there is no task here any more, as after any task's time.
    if call.is_earlier() && recorded.is_ok() {
        match call.forwarded_class(forwards_before, super::call_cancel::CANCEL_FORWARD_TIMEOUT_MS + 1_000).await {
            Some(CancelClass::Stopped) => {}
            Some(CancelClass::NotRunning) => {
                call.forget_earlier(&state.task_ctx);
                state.tasks.pin().remove(task_id);
                return DoorSettled::Record("the task is not found".into());
            }
            _ => return DoorSettled::Unknown,
        }
    }
    if let Err(e) = recorded {
        warn!("A2A tasks/cancel: the call's cancel was not recorded: {e}");
        if matches!(e, super::call_cancel::CancelRefusal::NotStanding { .. }) {
            return DoorSettled::NotStanding(format!("{e}; the task is kept, cancel it again").into());
        }
        return DoorSettled::Record(format!("the cancel could not be recorded; the task is kept, cancel it again: {e}").into());
    }
    record_canceled(state, task_id);
    DoorSettled::Record("the cancel's outcome is not known here; the task is kept, cancel it again".into())
}

/// **The delivery-unknown answer** (§9 O17): the cancel's write has not settled by the bound, or settled with its outcome
/// not known here ([`DoorSettled::Unknown`](super::call_cancel::DoorSettled::Unknown)), so the door answers what it
/// knows — the task as it stands, never `canceled`, with `metadata.mycelium.cancel = "delivery_unknown"` on it, as a
/// JSON-RPC **result** in every generation (a timeout or an unknown is never a negative: the receipts ADR, rule 3). It is told from
/// `NotDurable`'s `-32603` error by structure — `result` against `error`, and the marker. A record decided meanwhile
/// is answered as [`answer_from_record`] reads it. Counted (`door_answers_delivery_unknown`).
#[cfg(all(feature = "gateway", feature = "tls"))]
fn answer_delivery_unknown(state: &A2aState, task_id: &str, id: Option<Value>, generation: Generation) -> Value {
    let as_it_stands = state.tasks.pin().get(task_id).filter(|t| t.pending.is_some()).map(|t| match generation {
        Generation::Legacy => json!({ "id": task_id, "status": { "state": t.task.status.state } }),
        Generation::V03 | Generation::V10 => render_task(&t.task, &t.context_id, generation),
    });
    let Some(mut task) = as_it_stands else {
        return answer_from_record(state, task_id, id, generation, "the cancel's outcome is not known here; the task is kept, cancel it again", None);
    };
    task["metadata"] = json!({ "mycelium": { "cancel": super::call_cancel::DELIVERY_UNKNOWN } });
    state.task_ctx.call_issuer.cancel_forwards.door_answers_delivery_unknown.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    #[cfg(feature = "metrics")]
    metrics::counter!("mycelium_gateway_cancel_answers_delivery_unknown_total").increment(1);
    jsonrpc_ok(id, task)
}

/// `data.reason` of a cancel that is made and that another member writes over in the KV.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) const CANCEL_NOT_STANDING: &str = "cancel_not_standing";

/// **A cancel's answer, read from the task's record once it has done what it does** (ER26; the review's round 1, item
/// 2): `canceled` where the record says so — this cancel's or another's that won meanwhile — *"task already completed"*
/// where it holds a completion, and `-32603` with `pending` where the task is still pending (kept for a second cancel).
/// With `reason`, that answer carries it as `data.reason`.
#[cfg(all(feature = "gateway", feature = "tls"))]
fn answer_from_record(state: &A2aState, task_id: &str, id: Option<Value>, generation: Generation, pending: &str, reason: Option<&str>) -> Value {
    match state.tasks.pin().get(task_id) {
        Some(t) if t.pending.is_none() && t.task.status.state == "canceled" => {
            let answer = match generation {
                Generation::Legacy => json!({ "id": task_id, "status": { "state": "canceled" } }),
                Generation::V03 | Generation::V10 => render_task(&canceled_task(task_id), &t.context_id, generation),
            };
            jsonrpc_ok(id, answer)
        }
        Some(t) if t.pending.is_none() && t.task.status.state == "completed" => jsonrpc_error(id, -32002, "task already completed"),
        Some(_) => match reason {
            Some(reason) => jsonrpc_error_with_data(id, -32603, pending, json!({ "reason": reason })),
            None => jsonrpc_error(id, -32603, pending),
        },
        None => jsonrpc_error(id, -32001, "task not found"),
    }
}

// ── tasks/sendSubscribe SSE ───────────────────────────────────────────────────

/// One step of a streamed send, rendered per generation by [`stream_events`].
enum Step<'a> {
    Submitted,
    Working,
    /// The agent serving this task is waiting for a grant (adopter-surface X3, third PR): the status carries the
    /// pending request's id and nothing else, so an A2A client can be the supervisor's surface.
    InputRequired(&'a str),
    Completed(&'a Task),
    /// A cancel holds the task's record (ER26): the terminal `canceled`, which `tasks/get` and `tasks/cancel` read too.
    Canceled,
    /// A cancel left the record pending (ER26; not recorded, or the outcome unknown): no state is claimed — before 0.3
    /// an event with `error` `cancel_not_recorded` and `detail`
    /// and no `status`; in 0.3 and 1.0 a JSON-RPC error, `-32603`, as the cancel itself answers.
    Undecided,
    /// `error` and `detail` are the pre-0.2 event's fields, each present where it always was; 0.3 and
    /// 1.0 carry the same text as the failed status's message.
    /// `cause`, before 0.3: why the provider did not take the call's own mandate.
    Failed { error: Option<String>, detail: Option<String>, cause: Option<String> },
}

/// A failed step's `error`, `detail` and `cause`, as [`Step::Failed`] has them.
type FailedStep = (Option<String>, Option<String>, Option<String>);

/// The SSE events one step becomes. Before 0.3: one `task_status_update` event, its data the bare
/// object, exactly as `tasks/sendSubscribe` has always sent. In 0.3 and 1.0: unnamed events whose data
/// is a JSON-RPC response to the request (`id`) carrying a `Task`, a status update or an artifact
/// update — a completion is the artifact, then the terminal status.
fn stream_events(id: &Option<Value>, req: &SendRequest, step: Step<'_>) -> Vec<Event> {
    let (task_id, context_id, generation) = (req.task_id.as_str(), req.context_id.as_str(), req.generation);
    if generation == Generation::Legacy {
        let data = match step {
            Step::Submitted => json!({ "id": task_id, "status": { "state": "submitted" } }),
            Step::Working => json!({ "id": task_id, "status": { "state": "working" } }),
            Step::InputRequired(request) => json!({ "id": task_id, "status": { "state": "input-required", "message": { "role": "agent", "parts": [{ "type": "text", "text": format!("grant request {request}") }] } } }),
            Step::Completed(task) => serde_json::to_value(task).unwrap_or(Value::Null),
            Step::Canceled => json!({ "id": task_id, "status": { "state": "canceled" } }),
            Step::Undecided => json!({ "id": task_id, "error": "cancel_not_recorded", "detail": UNDECIDED }),
            Step::Failed { error, detail, cause } => {
                let mut v = json!({ "id": task_id, "status": { "state": "failed" } });
                if let Some(error) = error { v["error"] = json!(error); }
                if let Some(detail) = detail { v["detail"] = json!(detail); }
                if let Some(cause) = cause { v["cause"] = json!(cause); }
                v
            }
        };
        return vec![Event::default().event("task_status_update").data(data.to_string())];
    }
    let v03 = generation == Generation::V03;
    let event = |result: Value| Event::default().data(jsonrpc_ok(id.clone(), result).to_string());
    let status_update = |state: &str, message: Option<&str>, last: bool| {
        let mut status = json!({ "state": state_name(state, generation) });
        if let Some(text) = message {
            status["message"] = if v03 {
                json!({ "kind": "message", "messageId": format!("{task_id}-status"), "role": "agent",
                        "parts": [text_part(text, generation)] })
            } else {
                json!({ "messageId": format!("{task_id}-status"), "role": "ROLE_AGENT",
                        "parts": [text_part(text, generation)] })
            };
        }
        let update = json!({ "taskId": task_id, "contextId": context_id, "status": status });
        if v03 {
            let mut update = update;
            update["kind"] = json!("status-update");
            update["final"] = json!(last);
            update
        } else {
            json!({ "statusUpdate": update })
        }
    };
    match step {
        Step::Submitted => {
            let task = Task { id: task_id.to_string(), status: TaskStatus { state: "submitted".into() }, artifacts: vec![] };
            vec![event(render_send_result(&task, context_id, generation))]
        }
        Step::Working => vec![event(status_update("working", None, false))],
        Step::InputRequired(request) => vec![event(status_update("input-required", Some(&format!("grant request {request}")), false))],
        Step::Completed(task) => {
            let mut events: Vec<Event> = task.artifacts.iter().enumerate().map(|(i, a)| {
                let update = json!({ "taskId": task_id, "contextId": context_id,
                                     "artifact": render_artifact(task_id, i, a, generation), "lastChunk": true });
                if v03 {
                    let mut update = update;
                    update["kind"] = json!("artifact-update");
                    event(update)
                } else {
                    event(json!({ "artifactUpdate": update }))
                }
            }).collect();
            events.push(event(status_update("completed", None, true)));
            events
        }
        Step::Canceled => vec![event(status_update("canceled", None, true))],
        Step::Undecided => vec![Event::default().data(jsonrpc_error(id.clone(), -32603, UNDECIDED).to_string())],
        Step::Failed { error, detail, .. } => {
            let text = detail.or(error).unwrap_or_else(|| "the skill call failed".into());
            vec![event(status_update("failed", Some(&text), true))]
        }
    }
}

/// What a stream says of its task while the skill runs. **One task says all of it**, so that what is read, what is recorded and what is
/// said follow one another.
struct Telling {
    tc: Arc<TaskCtx>,
    /// The grant requests of the serving node.
    prefix: String,
    id: Option<Value>,
    req: SendRequest,
    mark: TaskMark,
    tx: tokio::sync::mpsc::Sender<Result<Event, Infallible>>,
    shutdown: tokio::sync::watch::Receiver<bool>,
}

impl Telling {
    /// A watch on the serving node's requests, and those that stand now.
    fn requests(&self) -> (tokio::sync::watch::Receiver<u64>, std::collections::BTreeSet<String>) {
        let rx = mycelium_core::kv_handle::KvHandle::from_core(Arc::clone(&self.tc.core)).subscribe_prefix(self.prefix.clone());
        (rx, self.open())
    }

    /// The requests standing on the serving node: unanswered, unconsumed and unexpired — the same reading as the supervisor's list. The
    /// record carries no task id, so this is the node's open requests, not this task's: stated on the feature page (#679's review,
    /// finding 4).
    fn open(&self) -> std::collections::BTreeSet<String> {
        let tc = &self.tc;
        #[cfg(feature = "tls")]
        let refused = |base: &str, now_ms: u64| super::grant_refusals::stands(tc, base, now_ms);
        // Nobody answers a request in a build without an identity.
        #[cfg(not(feature = "tls"))]
        let refused = |_: &str, _: u64| false;
        let now_ms = tc.hlc.decision_now_ms();
        let entries = crate::store::scan_kv_prefix(&tc.kv_state, &self.prefix);
        let answered: std::collections::HashSet<String> = entries.iter().filter_map(|(k, _)| k.strip_suffix("/issued").or_else(|| k.strip_suffix("/consumed")).map(str::to_string)).collect();
        entries.iter()
            .filter(|(k, v)| k.matches('/').count() == 2 && !answered.contains(k.as_ref())
                && serde_json::from_slice::<Value>(v).ok().and_then(|r| r["expires_at_ms"].as_u64()).is_some_and(|e| e > now_ms)
                && !refused(k, now_ms))
            .filter_map(|(k, _)| k.rsplit('/').next().map(str::to_string))
            .collect()
    }

    /// Record `state` and then say it (R9-02), so a `tasks/get` after the event reads the same; `false`: the record is no longer this
    /// send's (completed, cancelled), or the node stops, and there is no more to say. A closed stream is passed over: the record still moves.
    async fn say(&mut self, state: &str, step: Step<'_>) -> bool {
        if !self.mark.set(state) {
            return false;
        }
        for e in stream_events(&self.id, &self.req, step) {
            if !super::capability_ops::send_unless_shutdown(&self.tx, Ok(e), &mut self.shutdown).await && *self.shutdown.borrow() {
                return false;
            }
        }
        true
    }

    /// Every new request is reported once as `input-required`, and `working` returns when none this task reported still stands. When
    /// `due`, `working` is said too, unless something was said already.
    async fn while_it_runs(mut self, mut requests: tokio::sync::watch::Receiver<u64>, before: std::collections::BTreeSet<String>, due: impl std::future::Future<Output = ()>) {
        let mut due = std::pin::pin!(due);
        let (mut is_due, mut said, mut waiting) = (false, false, false);
        let mut reported: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        loop {
            tokio::select! { biased;
                // First: a request written before `working` is due is reported before it.
                changed = requests.changed() => { if changed.is_err() { return; } }
                _ = &mut due, if !is_due => {
                    is_due = true;
                    if !said && !self.say("working", Step::Working).await { return; }
                    said = true;
                    continue;
                }
            }
            let now = self.open();
            for r in now.difference(&before).filter(|r| !reported.contains(*r)).cloned().collect::<Vec<_>>() {
                if !self.say("input-required", Step::InputRequired(&r)).await { return; }
                reported.insert(r);
                (said, waiting) = (true, true);
            }
            if waiting && reported.iter().all(|r| !now.contains(r)) {
                if !self.say("working", Step::Working).await { return; }
                waiting = false;
            }
        }
    }
}

/// A streamed send in any generation — `tasks/sendSubscribe`, `message/stream`, `SendStreamingMessage`
/// — running the same doors as [`dispatch_send`]: the reservation (taken by the caller, moved in here),
/// skill resolution, the AE preflight with the request's own `_meta`, the mandate to the provider, the
/// evidence record. A refusal becomes a failed task rather than a silent drop, so the client learns
/// the same thing it would on a unary send.
pub(crate) async fn tasks_send_subscribe(
    state:    A2aState,
    caller:   Option<ResolvedPrincipal>,
    id:       Option<Value>,
    req:      SendRequest,
    reservation: TaskReservation,
) -> impl IntoResponse {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(8);

    // Emit "submitted" immediately.
    for e in stream_events(&id, &req, Step::Submitted) {
        let _ = tx.try_send(Ok(e));
    }

    // Every send below is raced against the node's shutdown, as #969's `watch_capabilities`: a client that stops
    // reading fills the channel, and an un-raced send then held the task past shutdown.
    let shutdown = state.task_ctx.shutdown_tx.subscribe();
    tokio::spawn(async move {
        let send_all = |events: Vec<Event>| {
            let (tx, mut shutdown) = (tx.clone(), shutdown.clone());
            async move {
                for e in events {
                    if !super::capability_ops::send_unless_shutdown(&tx, Ok(e), &mut shutdown).await { return; }
                }
            }
        };
        let skill_id = req.skill_id.clone();
        // The tasks that may emit a non-terminal status while the skill runs; aborted, and awaited, before the terminal
        // event, so nothing follows it.
        let mut running: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        let mark = reservation.marker();
        // Every way the stream ends is settled against the task's record (ER26), as on the unary send: `Err` is a
        // failed step's `error`, `detail` and `cause`.
        let outcome: Result<Task, FailedStep> = async {
            let target = match resolve_skill(&state.task_ctx, &skill_id) {
                Ok(target) => target,
                Err(u) => {
                    // #802's review, M2: the stream's `detail` names the transient case.
                    let detail = (u.passed_over > 0).then(|| gateway_caller::PROVIDER_NOT_PROMISED.to_string());
                    return Err((Some(u.why), detail, None));
                }
            };

            // What the stream says while the skill runs: `working` after a short delay, `input-required` while the serving
            // node's agent waits for a grant (adopter-surface X3, third PR; the records gossip, so the gateway sees them wherever
            // the agent is).
            //
            // The handle is kept and **aborted before every terminal event**, because this task outlives the outcome it was
            // announcing: a refusal resolves in about a millisecond, and a stream that then said `failed → working` would read as
            // a task that recovered from failing.
            let telling = Telling {
                tc: Arc::clone(&state.task_ctx), prefix: format!("grant/{}/", gateway_caller::node_principal(&target)),
                id: id.clone(), req: req.clone(), mark: mark.clone(), tx: tx.clone(), shutdown: shutdown.clone(),
            };
            // Read before the skill is called: a request it makes at once is new.
            let (requests, before) = telling.requests();
            running.push(tokio::spawn(telling.while_it_runs(requests, before, tokio::time::sleep(Duration::from_millis(100)))));

            // Identity-and-lifecycle I1: as on the unary send.
            let client_signed = match super::client_sig::at_door(&state.task_ctx, caller.as_ref().map(|c| c.principal()), &req.meta, "skill.invoke") {
                super::client_sig::AtDoor::Proceed(signed) => signed,
                super::client_sig::AtDoor::Refuse { message, .. } => return Err((Some(message), None, None)),
            };
            // Before the preflight claims a grant's use, as at `/mcp` and on the unary send (#744's review).
            #[cfg(feature = "tls")]
            if let Some(signed) = &client_signed
                && let Err(r) = super::client_sig::check_at_door(&state.task_ctx, caller.as_ref().map(|c| c.principal()), Ok(super::client_sig::door_binding_a2a(&skill_id, &req.text)), signed)
            {
                return Err((Some(format!("the client's signature on this call was refused: {}", r.code())), None, None));
            }
            #[cfg(all(feature = "gateway", feature = "tls"))]
            let preflight = super::http::ae_preflight(
                &state.task_ctx,
                caller.as_ref(),
                "skill.invoke",
                &format!("skill:{skill_id}@{target}"),
                &json!({ "text": &req.text }),
                // The request's own `_meta`, so a presented mandate is assessed here exactly as on a
                // unary send. This passed `Null` until 2026-09-25 (closure plan C2), so a stream call's
                // mandate was never read and a mandate-requiring rule refused every stream.
                &req.meta,
                super::http::ENFORCEMENT_POINT_A2A,
            )
            .await;
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if let super::http::Preflight::Refuse(refusal) = &preflight {
                return Err((Some(refusal.to_string()), None, None));
            }

            // The unary path's bound (its comment says why 30 s was too short for a multi-step skill); a streamed task
            // whose agent is waiting for a grant needs it too — a supervisor who answers after the dispatch times out
            // answers a task already reported failed (#679's review, finding 3). Stated on the feature page: the grant
            // window an A2A task can wait is bounded by this, not by `grant_window`.
            let timeout = Duration::from_secs(120);
            // Closure plan C2: the presented mandate travels to the provider, which verifies it itself.
            let mandate = gateway_caller::presented_mandate(&req.meta);
            let resource_claim = format!("skill:{skill_id}@{target}");
            let dispatch = gateway_caller::gateway_rpc_call_with_mandate(
                &state.task_ctx, caller.as_ref(), target,
                "skill.invoke".into(), Bytes::from(req.text.clone().into_bytes()), timeout, mandate,
                Some(&resource_claim),
                client_signed.as_ref(),
            );
            // I4, PR 3: as on the unary send, scoped with the task's call handle.
            #[cfg(all(feature = "gateway", feature = "tls"))]
            let dispatched = match reservation.call() {
                Some(sink) => super::call_cancel::CALL_SINK.scope(sink, dispatch).await,
                None => dispatch.await,
            };
            #[cfg(not(all(feature = "gateway", feature = "tls")))]
            let dispatched = dispatch.await;
            // As on the unary send: the gateway's own refusal before sending gives a claimed grant use back.
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if dispatched.is_err()
                && let Some(reason) = super::http::release_grant_claim_after(&state.task_ctx, &preflight, &dispatched).await
            {
                tracing::debug!(skill = %skill_id, reason, "refused before sending: the grant's use at this door is released");
            }

            #[cfg(all(feature = "gateway", feature = "tls"))]
            {
                super::http::ae_record_execution(&state.task_ctx, &preflight, observed_of_skill(&dispatched)).await;
            }

            match dispatched {
                Ok(reply) if let Some((reason, message, cause)) = provider_refusal(&reply) => {
                    warn!("A2A streamed send refused by the provider for skill {}: {message}", skill_id);
                    Err((Some(reason), Some(message), cause))
                }
                Ok(reply) => Ok(completed_task(req.task_id.clone(), reply)),
                Err(GatewayDispatchError::Rpc(e)) => {
                    warn!("A2A streamed send rpc_call failed for skill {}: {:?}", skill_id, e);
                    Err((None, None, None))
                }
                Err(e) => {
                    warn!("A2A streamed send refused for skill {}: {e}", skill_id);
                    Err((Some(e.reason().to_string()), Some(e.to_string()), None))
                }
            }
        }
        .await;

        // Whatever the outcome, it is terminal: no "working" or "input-required" may follow it. Awaited once aborted,
        // so one caught between its record and its event has finished before the terminal event is sent.
        for task in &running {
            task.abort();
        }
        for task in running {
            let _ = task.await;
        }
        let step_failed = |(error, detail, cause): FailedStep| Step::Failed { error, detail, cause };
        let events = match outcome {
            Ok(task) => match reservation.settle(SendEnd::Answer(task)).await {
                Settled::Completed(task) => stream_events(&id, &req, Step::Completed(&task)),
                Settled::Canceled(_) => stream_events(&id, &req, Step::Canceled),
                Settled::Undecided => stream_events(&id, &req, Step::Undecided),
                Settled::Failed => stream_events(&id, &req, step_failed((None, None, None))),
            },
            Err(failed) => match reservation.settle(SendEnd::of_error(failed.0.as_deref())).await {
                Settled::Canceled(_) => stream_events(&id, &req, Step::Canceled),
                Settled::Undecided => stream_events(&id, &req, Step::Undecided),
                Settled::Completed(_) | Settled::Failed => stream_events(&id, &req, step_failed(failed)),
            },
        };
        send_all(events).await;
    });

    let stream = tokio_stream::wrappers::ReceiverStream::new(rx);
    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ── Full JSON-RPC handler with SSE dispatch ───────────────────────────────────

pub(crate) async fn a2a_jsonrpc_full(
    State(state): State<A2aState>,
    caller:       Option<Extension<ResolvedPrincipal>>,
    #[cfg(feature = "tls")]
    federated:    Option<Extension<super::federation_http::FederatedIdentity>>,
    // `Bytes`, not `Json`, because a federated credential may bind these exact bytes and the
    // extractor would have thrown them away. Parsing is done here instead, which also lets a
    // malformed request be answered as JSON-RPC `-32700` rather than as a bare 400 — a JSON-RPC
    // endpoint that replies in a different protocol when it dislikes the input is its own small
    // dishonesty.
    headers:      axum::http::HeaderMap,
    raw:          axum::body::Bytes,
) -> axum::response::Response {
    // §9 O17: a cancel's answer is bounded from here — the request's arrival at this handler, its body read.
    let bound = cancel_bound(&state);
    // X4: a causal field carried as a header is never read — counted against this door.
    super::http::note_misplaced_causal_headers(&state.task_ctx, &headers, "a2a");
    let body: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            return Json(jsonrpc_error(None, -32700, &format!("parse error: {e}"))).into_response()
        }
    };
    // Item 7: inserted by the gateway's `/a2a` optional-auth layer (a bearer's principal, or
    // `anonymous`); a handler reached without it (a bare router in a unit test) dispatches with
    // no context and is refused at the dispatch.
    let caller = caller.map(|Extension(c)| c);
    #[cfg(feature = "tls")]
    let federated = federated.map(|Extension(f)| f);
    let id     = body.get("id").cloned();
    let method = body.get("method").and_then(|m| m.as_str()).unwrap_or("").to_string();
    let params = body.get("params").cloned().unwrap_or(Value::Null);

    // The method's generation and verb (plan row N). `tasks/get` and `tasks/cancel` are pre-0.2's and
    // 0.3's both: the task answers in the generation that created it.
    let (verb, generation) = match method.as_str() {
        "tasks/send" => (Verb::Send, Some(Generation::Legacy)),
        "message/send" => (Verb::Send, Some(Generation::V03)),
        "SendMessage" => (Verb::Send, Some(Generation::V10)),
        "tasks/sendSubscribe" => (Verb::Stream, Some(Generation::Legacy)),
        "message/stream" => (Verb::Stream, Some(Generation::V03)),
        "SendStreamingMessage" => (Verb::Stream, Some(Generation::V10)),
        "tasks/get" => (Verb::Get, None),
        "GetTask" => (Verb::Get, Some(Generation::V10)),
        "tasks/cancel" => (Verb::Cancel, None),
        "CancelTask" => (Verb::Cancel, Some(Generation::V10)),
        _ => return Json(jsonrpc_error(id, -32601, "method not found")).into_response(),
    };

    // Item 2 PR 8: federated calls are unary (§5's "authenticated unary calls"). Streaming would
    // need the credential re-checked per event; that is a revision of D5, not a silent extension.
    #[cfg(feature = "tls")]
    if federated.is_some() && verb == Verb::Stream {
        return Json(jsonrpc_error(id, -32003, "federated calls are unary: use SendMessage, message/send or tasks/send"))
            .into_response();
    }

    // A credential binds **one export**, and only a send authorises against it
    // (`FederationEdge::authorize`). A get or a cancel carries no export and takes no
    // caller, so a partner granted one export could read any task's completed artifact — including a
    // *native* caller's — or cancel it, by naming its id. Task ids are caller-supplied on
    // `tasks/send`, so they are enumerable. Refused here for the same reason streaming is: binding
    // them to an export is a revision of D5, not a silent extension.
    // Found by the Phase-C adversarial audit (items 1+2+7). That closed the federated half only;
    // the native half — any bearer, or none, reading any task — is closed by `A2aTask::owner`.
    #[cfg(feature = "tls")]
    if federated.is_some() && matches!(verb, Verb::Get | Verb::Cancel) {
        return Json(jsonrpc_error(
            id,
            -32004,
            "a federated credential binds one export: a task is not read or cancelled across the federation edge",
        ))
        .into_response();
    }

    let send_request = |generation: Generation| match generation {
        Generation::Legacy => Ok(SendRequest::legacy(&state, &params)),
        Generation::V03 | Generation::V10 => SendRequest::current(&state, &id, &params, generation),
    };

    let result: Value = match verb {
        Verb::Stream => {
            let req = match send_request(generation.unwrap_or(Generation::Legacy)) {
                Ok(req) => req,
                Err(error) => return Json(error).into_response(),
            };
            // Claimed before the stream's task is spawned (#587 F5), and moved into it: a failed or
            // refused stream drops it, removing the pending entry.
            let reservation =
                match reserve_task(&state, &req.task_id, &req.context_id, req.generation, &task_owner(caller.as_ref())) {
                    Ok(reservation) => reservation,
                    Err(why) => return Json(why.refusal(id)).into_response(),
                };
            return tasks_send_subscribe(state, caller, id, req, reservation).await.into_response();
        }
        Verb::Send => match send_request(generation.unwrap_or(Generation::Legacy)) {
            Ok(req) => handle_send(
                &state,
                caller.as_ref(),
                #[cfg(feature = "tls")]
                federated.as_ref(),
                id.clone(),
                &req,
                &raw,
            ).await,
            Err(error) => error,
        },
        Verb::Get    => handle_tasks_get(&state, caller.as_ref(), id.clone(), &params, generation),
        Verb::Cancel => handle_tasks_cancel_from(&state, caller.as_ref(), id.clone(), &params, generation, bound).await,
    };
    Json(result).into_response()
}

/// What a JSON-RPC method does, whichever generation names it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb { Send, Stream, Get, Cancel }

// ── Router (updated to use full handler with SSE) ─────────────────────────────

/// Returns the A2A router. Use this variant when `tasks/sendSubscribe` SSE support is needed.
pub(crate) fn a2a_router_full(
    task_ctx: Arc<TaskCtx>,
    tasks:    Arc<papaya::HashMap<String, A2aTask>>,
) -> Router {
    let state = A2aState { task_ctx, tasks };
    Router::new()
        .route("/.well-known/agent-card.json", get(agent_card_handler))
        // The pre-0.3 path, kept for one release (`deprecations.md` §46).
        .route("/.well-known/agent.json",      get(agent_card_handler))
        .route("/a2a",                         post(a2a_jsonrpc_full))
        .with_state(state)
}

// ── Unit tests ────────────────────────────────────────────────────────────────

/// ER26: one reading of a cancelled task, and D13's refusal of a non-blocking send.
#[cfg(test)]
#[path = "a2a_er26_tests.rs"]
mod er26_tests;

#[cfg(test)]
mod tests {
    /// The 1.0 state names: an uppercased hyphen is not an enum value an `a2a-sdk` client accepts (#679's review,
    /// finding 1; seen failing first as `TASK_STATE_INPUT-REQUIRED`).
    #[test]
    fn a_hyphenated_state_is_an_underscored_1_0_name() {
        assert_eq!(super::state_name("input-required", super::Generation::V10), "TASK_STATE_INPUT_REQUIRED");
        assert_eq!(super::state_name("working", super::Generation::V10), "TASK_STATE_WORKING");
        assert_eq!(super::state_name("input-required", super::Generation::V03), "input-required");
        assert_eq!(super::state_name("input-required", super::Generation::Legacy), "input-required");
    }

    use super::*;

    /// **Only the node's refusal bodies read as a refusal** (#745's confirm round, item 5): `rpc_rx`'s caller-context
    /// refusal and the provider-enforcement refusal, exactly; a skill's output that merely has `error` and `reason` is
    /// its output. Seen failing first with any object holding a string `error` and `reason` read as a refusal.
    #[test]
    fn only_the_nodes_refusal_bodies_read_as_refusals() {
        let caller = br#"{"error":"caller context refused: the client's signature on this call was refused: client_key_unknown","reason":"client_key_unknown"}"#;
        let provider = br#"{"error":"authority not established","reason":"authority_not_established","data":{"checked":[]}}"#;
        assert_eq!(provider_refusal(caller).map(|r| r.0), Some("client_key_unknown".into()));
        assert_eq!(provider_refusal(provider).map(|r| r.0), Some("authority_not_established".into()));
        let barred = br#"{"error":"the call may have been cancelled","reason":"authority_not_established","data":{"cause":"barred"}}"#;
        let (reason, message, cause) = provider_refusal(barred).unwrap();
        assert_eq!((message.as_str(), cause.as_deref()), ("the call may have been cancelled", Some("barred")), "why the call's mandate was not taken");
        assert_eq!(reason_and_cause(reason, cause), json!({ "reason": "authority_not_established", "cause": "barred" }));
        assert_eq!(reason_and_cause("unsigned".into(), None), json!({ "reason": "unsigned" }));
        for output in [&br#"{"error":"the forecast service is down","reason":"upstream"}"#[..], br#"{"error":"x","reason":"y","detail":1}"#, br#""caller context refused""#, b"plain text"] {
            assert_eq!(provider_refusal(output), None, "a skill's output read as a refusal: {}", String::from_utf8_lossy(output));
        }
    }
    use crate::{GossipAgent, GossipConfig, NodeId};

    /// A call its provider withdrew while it ran is unknown in this gateway's evidence; one it refused has failed.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[test]
    fn a_stopped_call_is_recorded_unknown_and_a_refused_one_failed() {
        use crate::agent::action_evaluator::Execution;
        let refusal = |reason: &str| Ok(Bytes::from(json!({ "error": reason, "reason": reason, "data": {} }).to_string()));
        assert_eq!(observed_of_skill(&refusal("cancelled")), Execution::Unknown);
        assert_eq!(observed_of_skill(&refusal("not_admitted")), Execution::Failed);
        assert_eq!(observed_of_skill(&Ok(Bytes::from_static(b"done"))), Execution::Completed);
        assert_eq!(observed_of_skill(&Err(GatewayDispatchError::Rpc(crate::RpcError::Timeout))), Execution::Unknown);
    }

    /// **The card named the gossip port.** Its `url` was built from the node's gossip address, so an A2A
    /// client that follows the card (the current `a2a-sdk`, which Strands Agents uses) posted to the gossip
    /// listener without `/a2a` and failed with a network error (plan row N; the 2026-10-12 probe,
    /// `docs/plans/external/2026-10-12-a2a-sdk-probe/`). The card now names the gateway: its scheme
    /// (`https` under `gateway_tls`), the advertised host, its port and `/a2a`.
    #[tokio::test]
    async fn the_agent_card_names_the_gateways_a2a_endpoint_not_the_gossip_port() {
        let card_url = |cfg: GossipConfig, node: NodeId| async move {
            let agent = GossipAgent::new(node, cfg);
            let state = A2aState { task_ctx: Arc::clone(&agent.task_ctx), tasks: Arc::new(papaya::HashMap::new()) };
            let resp = agent_card_handler(State(state)).await.into_response();
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.expect("body");
            let v: Value = serde_json::from_slice(&body).expect("card json");
            v["url"].as_str().expect("url").to_string()
        };
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(9092);
        cfg.http_addr = "127.0.0.1".into();
        assert_eq!(card_url(cfg, NodeId::new("127.0.0.1", 8091).unwrap()).await, "http://127.0.0.1:9092/a2a",
            "the card must name the gateway's /a2a, not the gossip port");

        // A gateway bound to every interface is reached at the node's own address.
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(9092);
        cfg.http_addr = "0.0.0.0".into();
        assert_eq!(card_url(cfg, NodeId::new("10.0.0.7", 8091).unwrap()).await, "http://10.0.0.7:9092/a2a");
    }

    /// **Plan row N: the card where a current client reads it.** The 2026-10-12 probe found the
    /// current `a2a-sdk` (1.2.2, the library Strands Agents uses) reading `/.well-known/agent-card.json`
    /// (404 here) and, given the card, choosing its transport from `supportedInterfaces`, which the card
    /// did not have. The card now names `/a2a` once per protocol version it serves, 1.0 first, and says
    /// how a message reaches a skill. (That the path is mounted and public is
    /// `every_registered_route_is_in_the_public_set_or_closed`'s, from the route tables.)
    #[tokio::test]
    async fn the_card_names_a2a_once_per_protocol_version_and_how_a_message_reaches_a_skill() {
        let card = |agent: GossipAgent| async move {
            let state = A2aState { task_ctx: Arc::clone(&agent.task_ctx), tasks: Arc::new(papaya::HashMap::new()) };
            let resp = agent_card_handler(State(state)).await.into_response();
            let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.expect("body");
            serde_json::from_slice::<Value>(&body).expect("card json")
        };
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(9092);
        cfg.http_addr = "127.0.0.1".into();
        let v = card(GossipAgent::new(NodeId::new("127.0.0.1", 8091).unwrap(), cfg.clone())).await;
        let interfaces = v["supportedInterfaces"].as_array().expect("supportedInterfaces");
        let versions: Vec<&str> = interfaces.iter().map(|i| i["protocolVersion"].as_str().unwrap()).collect();
        assert_eq!(versions, ["1.0", "0.3"], "{v}");
        for i in interfaces {
            assert_eq!(i["url"], "http://127.0.0.1:9092/a2a", "{v}");
            assert_eq!(i["protocolBinding"], "JSONRPC", "{v}");
        }
        assert_eq!(v["url"], "http://127.0.0.1:9092/a2a", "the pre-0.3 field is kept: {v}");
        assert!(v["description"].as_str().unwrap().contains("is refused"), "no default, and the card says so: {v}");

        let agent = GossipAgent::new(NodeId::new("127.0.0.1", 8091).unwrap(), cfg).with_a2a_default_skill("depot", "dispatch");
        let v = card(agent).await;
        assert!(v["description"].as_str().unwrap().contains("goes to depot/dispatch"), "the default is stated: {v}");
    }

    /// **Plan row N: a standard client never sends `skillId`.** A 0.3 / 1.0 send names its skill in
    /// `metadata.skillId` — the message's or the request's — or reaches the declared default skill, or
    /// is refused `-32602` naming `metadata.skillId`; two different names are refused; a `taskId` is
    /// refused `-32004` (each message is its own task); the first part is read as text, or its `data`
    /// as JSON, and anything else is `-32005`; the request's `metadata._meta` is what the AE preflight
    /// and the mandate reader see, as `params._meta` is on `tasks/send`.
    #[test]
    fn a_current_send_names_its_skill_in_metadata_or_reaches_the_default() {
        let state = |default: Option<(&str, &str)>| {
            let mut agent = GossipAgent::new(NodeId::new("127.0.0.1", 0).unwrap(), GossipConfig::default());
            if let Some((ns, name)) = default {
                agent = agent.with_a2a_default_skill(ns, name);
            }
            A2aState { task_ctx: Arc::clone(&agent.task_ctx), tasks: Arc::new(papaya::HashMap::new()) }
        };
        let id = Some(json!(1));
        let msg = |extra: Value| {
            let mut m = json!({ "messageId": "m", "role": "ROLE_USER", "parts": [{ "text": "go" }] });
            if let (Some(m), Some(e)) = (m.as_object_mut(), extra.as_object()) {
                m.extend(e.clone());
            }
            m
        };
        let bare = state(None);
        let current = |st: &A2aState, params: Value| SendRequest::current(st, &id, &params, Generation::V10);

        // No skill named, no default: refused, and the refusal names where a skill is named.
        let e = current(&bare, json!({ "message": msg(json!({})) })).err().expect("refused");
        assert_eq!(e["error"]["code"], -32602, "{e}");
        assert!(e["error"]["message"].as_str().unwrap().contains("metadata.skillId"), "{e}");
        // The message's metadata, or the request's.
        let r = current(&bare, json!({ "message": msg(json!({ "metadata": { "skillId": "a/b" } })) })).unwrap();
        assert_eq!(r.skill_id, "a/b");
        let r = current(&bare, json!({ "message": msg(json!({})), "metadata": { "skillId": "c/d" } })).unwrap();
        assert_eq!(r.skill_id, "c/d");
        assert_eq!(r.text, "go");
        // Both, naming different skills: refused rather than one silently preferred.
        let e = current(&bare, json!({ "message": msg(json!({ "metadata": { "skillId": "a/b" } })),
                                       "metadata": { "skillId": "c/d" } })).err().expect("refused");
        assert_eq!(e["error"]["code"], -32602, "{e}");
        let e = current(&bare, json!({ "message": msg(json!({ "metadata": { "skillId": 7 } })) })).err().expect("refused");
        assert_eq!(e["error"]["code"], -32602, "{e}");

        // A declared default: reached when nothing is named, overridden when something is.
        let defaulted = state(Some(("depot", "dispatch")));
        assert_eq!(current(&defaulted, json!({ "message": msg(json!({})) })).unwrap().skill_id, "depot/dispatch");
        assert_eq!(
            current(&defaulted, json!({ "message": msg(json!({ "metadata": { "skillId": "a/b" } })) })).unwrap().skill_id,
            "a/b"
        );
        // A default that is not a skill name is not set.
        assert!(state(Some(("depot", "a/b"))).task_ctx.a2a_default_skill.get().is_none());

        // Each message is its own task; the task id is never the caller's.
        let e = current(&defaulted, json!({ "message": msg(json!({ "taskId": "someone-elses" })) })).err().expect("refused");
        assert_eq!(e["error"]["code"], -32004, "{e}");
        let r = current(&defaulted, json!({ "message": msg(json!({ "contextId": "ctx-1" })) })).unwrap();
        assert_eq!(r.context_id, "ctx-1");
        assert_ne!(r.task_id, "ctx-1");

        // Parts: text, data as JSON, nothing else; at least one.
        let parts = |p: Value| json!({ "message": { "messageId": "m", "role": "ROLE_USER", "parts": p } });
        assert_eq!(current(&defaulted, parts(json!([{ "data": { "n": 1 } }]))).unwrap().text, r#"{"n":1}"#);
        assert_eq!(current(&defaulted, parts(json!([{ "kind": "text", "text": "v03" }]))).unwrap().text, "v03");
        assert_eq!(current(&defaulted, parts(json!([{ "url": "https://x/y" }]))).err().unwrap()["error"]["code"], -32005);
        assert_eq!(current(&defaulted, parts(json!([]))).err().unwrap()["error"]["code"], -32602);
        assert_eq!(current(&defaulted, json!({})).err().unwrap()["error"]["code"], -32602);

        // The mandate and operation id ride in the request's `metadata._meta`.
        let r = current(&defaulted, json!({ "message": msg(json!({})),
                                            "metadata": { "_meta": { "mandate": { "m": 1 }, "operation_id": "op" } } })).unwrap();
        assert_eq!(gateway_caller::presented_mandate(&r.meta), Some(&json!({ "m": 1 })));
        assert_eq!(r.meta["_meta"]["operation_id"], "op");
    }

    /// **Plan row N: the current methods, end to end.** `SendMessage` (1.0) and `message/send` (0.3)
    /// reach the skill and answer in their generation's shapes; `GetTask` and `CancelTask` keep the
    /// owner rule; `tasks/get` answers a task in the generation that created it, since pre-0.2 and 0.3
    /// share the name; the streamed sends emit submitted, the artifact and a terminal completed status
    /// as JSON-RPC responses; a `taskId` is refused before any dispatch. Seen failing first: every new
    /// method answered `-32601` (method not found).
    #[cfg(feature = "compliance")]
    #[tokio::test]
    async fn the_current_a2a_methods_reach_the_skill_and_answer_in_their_generations_shapes() {
        use crate::capability::Capability;
        use crate::test_util::alloc_port;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let gossip_port = alloc_port();
        let http_port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.gateway_scoped_tokens = vec![
            crate::GatewayToken::new("alice-tok", vec!["kv:read".into()]),
            crate::GatewayToken::new("bob-tok", vec!["kv:read".into()]),
        ];
        let agent = Arc::new(
            GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg)
                .with_a2a()
                .with_a2a_default_skill("depot", "dispatch"),
        );
        agent.start().await.unwrap();
        let _reg = agent.capabilities().advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
        let ran = Arc::new(AtomicUsize::new(0));
        {
            let (agent, ran) = (Arc::clone(&agent), Arc::clone(&ran));
            let mut rx = agent.service().rpc_rx("skill.invoke");
            tokio::spawn(async move {
                while let Some(req) = rx.recv().await {
                    ran.fetch_add(1, Ordering::SeqCst);
                    agent.service().rpc_respond(&req, b"dispatched".to_vec());
                }
            });
        }
        crate::agent::capability_ops::until_advertised(&agent.task_ctx, "depot", "dispatch").await;

        let http = reqwest::Client::new();
        let base = format!("http://127.0.0.1:{http_port}");
        let raw = |bearer: Option<&str>, method: &str, params: Value| {
            let (http, url, method) = (http.clone(), format!("{base}/a2a"), method.to_string());
            let bearer = bearer.map(str::to_owned);
            async move {
                let mut req = http.post(&url).json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}));
                if let Some(b) = bearer {
                    req = req.bearer_auth(b);
                }
                let r = req.send().await.unwrap();
                assert_eq!(r.status(), 200, "answered as JSON-RPC");
                r.text().await.unwrap()
            }
        };
        let call = |bearer: Option<&'static str>, method: &'static str, params: Value| {
            let fut = raw(bearer, method, params);
            async move { serde_json::from_str::<Value>(&fut.await).unwrap() }
        };
        // A message as a 1.0 client sends it (no skill: the default), and as a 0.3 client does.
        let v10 = json!({ "message": { "messageId": "m1", "role": "ROLE_USER", "parts": [{ "text": "go" }] } });
        let v03 = json!({ "message": { "kind": "message", "messageId": "m2", "role": "user",
                                       "parts": [{ "kind": "text", "text": "go" }] } });

        // The card, at the path the SDK reads.
        let card: Value = http.get(format!("{base}/.well-known/agent-card.json")).send().await.unwrap().json().await.unwrap();
        assert_eq!(card["supportedInterfaces"][0]["url"], format!("{base}/a2a"), "{card}");

        // 1.0: `{ task: … }`, `TASK_STATE_*`, bare text parts with an artifact id.
        let v = call(Some("alice-tok"), "SendMessage", v10.clone()).await;
        let task = &v["result"]["task"];
        assert_eq!(task["status"]["state"], "TASK_STATE_COMPLETED", "{v}");
        assert_eq!(task["artifacts"][0]["parts"][0], json!({ "text": "dispatched" }), "{v}");
        assert!(task["artifacts"][0]["artifactId"].is_string() && task["contextId"].is_string(), "{v}");
        let t10 = task["id"].as_str().unwrap().to_string();
        assert_eq!(ran.load(Ordering::SeqCst), 1);

        // 0.3: the task itself, `kind`-tagged, lower-case states.
        let v = call(Some("alice-tok"), "message/send", v03.clone()).await;
        assert_eq!(v["result"]["kind"], "task", "{v}");
        assert_eq!(v["result"]["status"]["state"], "completed", "{v}");
        assert_eq!(v["result"]["artifacts"][0]["parts"][0], json!({ "kind": "text", "text": "dispatched" }), "{v}");
        let t03 = v["result"]["id"].as_str().unwrap().to_string();
        assert_eq!(ran.load(Ordering::SeqCst), 2);

        // `GetTask` and `CancelTask` keep the owner rule; the creator reads its task in 1.0's shape.
        let v = call(Some("alice-tok"), "GetTask", json!({ "id": t10 })).await;
        assert_eq!(v["result"]["status"]["state"], "TASK_STATE_COMPLETED", "{v}");
        for who in [Some("bob-tok"), None] {
            for method in ["GetTask", "CancelTask"] {
                let v = call(who, method, json!({ "id": t10 })).await;
                assert_eq!(v["error"]["code"], -32004, "{who:?} {method}: {v}");
            }
        }
        let v = call(Some("alice-tok"), "CancelTask", json!({ "id": t10 })).await;
        assert_eq!(v["error"]["code"], -32002, "a completed task is not cancelable: {v}");
        // `tasks/get` answers in the generation that created the task: 0.3 here, pre-0.2 for `tasks/send`'s.
        let v = call(Some("alice-tok"), "tasks/get", json!({ "id": t03 })).await;
        assert_eq!(v["result"]["kind"], "task", "{v}");
        let v = call(Some("alice-tok"), "tasks/send", json!({ "id": "t-legacy", "skillId": "depot/dispatch",
            "message": { "role": "user", "parts": [{ "type": "text", "text": "go" }] } })).await;
        assert_eq!(v["result"]["artifacts"][0]["parts"][0], json!({ "type": "text", "text": "dispatched" }), "{v}");
        let v = call(Some("alice-tok"), "tasks/get", json!({ "id": "t-legacy" })).await;
        assert!(v["result"].get("kind").is_none() && v["result"]["status"]["state"] == "completed", "{v}");
        assert_eq!(ran.load(Ordering::SeqCst), 3);

        // A pre-0.2 re-send naming a task `SendMessage` created is refused, not run again over it
        // (#633 review, finding 2; seen failing first: the skill ran and the task was replaced).
        let v = call(Some("alice-tok"), "tasks/send", json!({ "id": t10, "skillId": "depot/dispatch",
            "message": { "role": "user", "parts": [{ "type": "text", "text": "over" }] } })).await;
        assert_eq!(v["error"]["code"], -32004, "{v}");
        assert_eq!(ran.load(Ordering::SeqCst), 3, "nothing dispatched for the refused re-send");
        let v = call(Some("alice-tok"), "GetTask", json!({ "id": t10 })).await;
        assert_eq!(v["result"]["artifacts"][0]["parts"][0]["text"], "dispatched", "the task is unchanged: {v}");

        // A `taskId` is refused before anything is dispatched.
        let mut cont = v10.clone();
        cont["message"]["taskId"] = json!(t10);
        assert_eq!(call(Some("alice-tok"), "SendMessage", cont).await["error"]["code"], -32004);
        assert_eq!(ran.load(Ordering::SeqCst), 3, "nothing dispatched for the refused send");

        // The streams: every event a JSON-RPC response to the request; submitted first, the artifact,
        // and the terminal completed status last.
        let events = |body: String| -> Vec<Value> {
            body.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(|d| serde_json::from_str::<Value>(d.trim()).expect("event data is JSON"))
                .collect()
        };
        let e = events(raw(Some("alice-tok"), "SendStreamingMessage", v10.clone()).await);
        assert!(e.iter().all(|e| e["jsonrpc"] == "2.0" && e["id"] == 1), "{e:?}");
        assert_eq!(e[0]["result"]["task"]["status"]["state"], "TASK_STATE_SUBMITTED", "{e:?}");
        assert!(e.iter().any(|e| e["result"]["artifactUpdate"]["artifact"]["parts"][0]["text"] == "dispatched"), "{e:?}");
        assert_eq!(e.last().unwrap()["result"]["statusUpdate"]["status"]["state"], "TASK_STATE_COMPLETED", "{e:?}");
        let e = events(raw(Some("alice-tok"), "message/stream", v03.clone()).await);
        assert_eq!(e[0]["result"]["kind"], "task", "{e:?}");
        assert!(e.iter().any(|e| e["result"]["kind"] == "artifact-update"), "{e:?}");
        let last = &e.last().unwrap()["result"];
        assert_eq!((last["kind"].as_str(), last["status"]["state"].as_str(), last["final"].as_bool()),
                   (Some("status-update"), Some("completed"), Some(true)), "{e:?}");
        assert_eq!(ran.load(Ordering::SeqCst), 5);

        agent.shutdown().await;
    }

    fn make_ctx() -> Arc<TaskCtx> {
        let agent = GossipAgent::new(
            NodeId::new("127.0.0.1", 0).unwrap(),
            GossipConfig::default(),
        );
        Arc::clone(&agent.task_ctx)
    }

    /// **`/a2a` was unguarded.** The evaluator ran on `tools/call` only, so a remit enforced at the
    /// MCP edge could be walked around by choosing the other door — and the evidence would have gone
    /// on saying `coverage.complete: false`, truthfully, while nothing was enforced there at all.
    ///
    /// This exercises the shared preflight with the A2A route's own parameters and asserts the
    /// evidence names that route. The SSE call site above is compile-checked; standing up the
    /// streaming stack to re-test the same function would buy little.
    #[cfg(feature = "compliance")]
    #[tokio::test]
    async fn the_a2a_edge_refuses_and_records_under_its_own_enforcement_point() {
        use crate::test_util::alloc_port;
        use crate::{AeEvidence, AeReference, Execution, ReferenceEvaluator, Rule};
        use super::super::evidence_journal::{self, EvidenceJournal, EvidenceProfile};

        let port = alloc_port();
        let cert_dir = std::env::temp_dir().join(format!("ae-a2a-{port}"));
        let journal_path =
            std::env::temp_dir().join(format!("ae-a2a-journal-{port}")).join("evidence.log");
        let _ = std::fs::remove_dir_all(&cert_dir);
        let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
        let mut cfg = GossipConfig::default();
        cfg.bind_port = port;
        cfg.tls = Some({
            let mut tls = crate::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg));
        agent.with_evidence_journal(
            EvidenceJournal::open(&journal_path, EvidenceProfile::Strict).unwrap(),
        );

        let resource = "skill:danger@127.0.0.1:1".to_string();
        agent.with_action_evaluator(Arc::new(
            ReferenceEvaluator::new("rev-a2a")
                .with_catalogue("cat-test", "1")
                .map_action("skill.invoke", resource.clone())
                .prohibit(Rule::new("*", "skill.invoke", resource.clone())),
        ));
        agent.start().await.unwrap();

        let refusal = super::super::http::ae_preflight(
            &agent.task_ctx,
            None,
            "skill.invoke",
            &resource,
            &json!({ "text": "please do the forbidden thing" }),
            &Value::Null,
            super::super::http::ENFORCEMENT_POINT_A2A,
        )
        .await;
        let super::super::http::Preflight::Refuse(refusal) = refusal else {
            panic!("a prohibited skill must be refused at the A2A edge")
        };
        assert_eq!(refusal.json_rpc_code(), -32030);
        assert_eq!(refusal.reason(), "action_denied");

        // The evidence is in the node-local journal, in full.
        agent.task_ctx.evidence_journal.get().unwrap().refusals_recorded().await;
        let journalled: Vec<AeEvidence> = evidence_journal::read_evidence_journal(&journal_path)
            .unwrap()
            .iter()
            .map(|b| serde_json::from_slice(b).expect("an AE evidence record"))
            .collect();
        assert_eq!(journalled.len(), 1, "the A2A decision is recorded like any other");
        let e = &journalled[0];
        assert_eq!(e.enforcement_point, super::super::http::ENFORCEMENT_POINT_A2A);
        assert_eq!(e.operation, "skill.invoke");
        assert_eq!(e.resource, resource);
        assert_eq!(e.execution, Execution::None, "nothing ran, and this point can say so");

        // The chain carries a reference — and not the skill that was asked for.
        let chain = agent.audit_stream(agent.node_id());
        let refs: Vec<AeReference> = chain
            .iter()
            .filter_map(|r| AeReference::from_detail(r.record.detail.as_deref()))
            .collect();
        assert_eq!(refs.len(), 1);
        assert!(refs[0].journal_sha256.is_some());
        let gossiped: String = chain
            .iter()
            .map(|r| format!("{}|{}", r.record.target, r.record.detail.clone().unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !gossiped.contains("skill:danger"),
            "the A2A resource reached the gossiped chain; §5 forbids it.\n{gossiped}"
        );

        agent.shutdown().await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        let _ = std::fs::remove_dir_all(journal_path.parent().unwrap());
    }

    #[test]
    fn agent_card_from_empty_caps() {
        let ctx   = make_ctx();
        let kv    = &ctx.kv_state;
        let pairs = scan_kv_prefix(kv, "cap/");
        assert!(pairs.is_empty(), "fresh agent has no caps");
    }

    /// The card lists what an agent can be asked to do, not the fleet's plumbing: a provisioning tier, a
    /// shed mark, model metadata, the librarian and the blob cache are capabilities nobody invokes as a skill.
    #[test]
    fn agent_card_leaves_out_infrastructure_capabilities() {
        use crate::capability::Capability;
        use crate::framing::make_gossip_update;
        use crate::store::apply_and_notify;
        let ctx = make_ctx();
        for (ns, name) in [("demo", "echo"), ("prov-shed", "demo:echo:00ff"), ("llm", "loading"), ("demo", "installable"),
                           ("llm-meta", "qwen"), ("artifact", "librarian"), ("reason", "blob-cache"),
                           // A companion's election and role marks (the review of #550).
                           ("tuple", "orders.primary"), ("blackboard", "plan.secondary"), ("tuple", "orders.candidate"),
                           ("wiki", "council.curator"), ("tuple", "orders.store"),
                           // A prompt skill answers llm.invoke, which `/a2a` does not send.
                           ("llm", "qwen3")] {
            let key = format!("cap/127.0.0.1:9001/{ns}/{name}");
            let upd = make_gossip_update(&ctx.node_id, 5, std::sync::Arc::from(key.as_str()),
                Capability::new(ns, name).encode(), false, &ctx.hlc);
            apply_and_notify(&ctx.kv_state, &upd);
        }
        apply_and_notify(&ctx.kv_state, &make_gossip_update(&ctx.node_id, 5, std::sync::Arc::from("prompts/llm/qwen3"),
            bytes::Bytes::from_static(b"{}"), false, &ctx.hlc));
        // The provider's caller-context marker, held: a provider without it is not one `/a2a` sends to (#802).
        apply_and_notify(&ctx.kv_state, &make_gossip_update(&ctx.node_id, 5, std::sync::Arc::from("sys/caller-context/127.0.0.1:9001"),
            bytes::Bytes::from_static(b"1"), false, &ctx.hlc));
        let ids = card_skill_ids(&ctx);
        assert_eq!(ids, std::collections::HashSet::from(["demo/echo".to_string()]), "{ids:?}");
        // tasks/send agrees with the card: what the card leaves out does not resolve.
        assert!(resolve_skill(&ctx, "demo/echo").is_ok());
        for id in ["prov-shed/demo:echo:00ff", "artifact/librarian", "tuple/orders.primary", "llm/qwen3"] {
            assert!(resolve_skill(&ctx, id).is_err(), "{id} resolved");
        }
        assert!(resolve_skill(&ctx, "llm/qwen3").unwrap_err().why.contains("/gateway/llm/call"));
    }

    /// **A crashed provider's advertisement is never tombstoned** — it evaporates at its readers,
    /// which skip an entry older than three refresh intervals (`CapEntry::is_fresh`, rule `kv.expiry`).
    /// `/a2a` decoded `cap/` with `Capability::decode` and never asked, so `tasks/send` could route to
    /// a dead node and the card listed its skill indefinitely (the review of #730).
    #[test]
    fn a_stale_provider_is_neither_routed_to_nor_listed_on_the_card() {
        use crate::capability::{CapEntry, Capability};
        use crate::framing::make_gossip_update_stamped;
        use crate::store::apply_and_notify;
        let ctx = make_ctx();
        let now = mycelium_core::sim_seam::wall_now_ms();
        let seed = |node: &str, ns: &str, name: &str, written_ms: u64| {
            let entry = CapEntry { capability: Capability::new(ns, name), refresh_interval_ms: 1_000 };
            let key = format!("cap/{node}/{ns}/{name}");
            apply_and_notify(&ctx.kv_state, &make_gossip_update_stamped(&ctx.node_id, 5, std::sync::Arc::from(key.as_str()),
                entry.encode(), false, crate::hlc::pack(written_ms, 0)));
        };
        seed("127.0.0.1:9001", "demo", "echo", now);           // live
        seed("127.0.0.1:9002", "demo", "echo", now - 60_000);  // crashed a minute ago: 60 s > 3 × 1 s
        seed("127.0.0.1:9003", "demo", "dead", now - 60_000);  // its only provider crashed
        // Every provider's caller-context marker held, so staleness alone decides here (#802).
        for node in ["127.0.0.1:9001", "127.0.0.1:9002", "127.0.0.1:9003"] {
            apply_and_notify(&ctx.kv_state, &crate::framing::make_gossip_update(&ctx.node_id, 5,
                std::sync::Arc::from(format!("sys/caller-context/{node}").as_str()), bytes::Bytes::from_static(b"1"), false, &ctx.hlc));
        }

        let providers: Vec<String> = resolve_providers(&ctx, &CapFilter::new("demo", "echo"))
            .into_iter().map(|(n, _)| n.to_string()).collect();
        assert_eq!(providers, vec!["127.0.0.1:9001".to_string()], "a stale provider was routed to");
        assert!(resolve_skill(&ctx, "demo/dead").is_err(), "tasks/send resolved a skill whose only provider is stale");
        let ids = card_skill_ids(&ctx);
        assert_eq!(ids, std::collections::HashSet::from(["demo/echo".to_string()]), "the card lists a dead skill: {ids:?}");
    }

    #[test]
    fn agent_card_deduplicates_skills() {
        use crate::capability::Capability;
        use crate::framing::make_gossip_update;
        use crate::store::apply_and_notify;

        let ctx  = make_ctx();
        let node = ctx.node_id.clone();
        let cap  = Capability::new("compute", "gpu");
        let bytes = cap.encode();

        // Two cap/ entries for the same (ns, name) from different nodes, each with its caller-context marker (#802).
        for suffix in ["cap/127.0.0.1:9001/compute/gpu", "cap/127.0.0.1:9002/compute/gpu",
                       "sys/caller-context/127.0.0.1:9001", "sys/caller-context/127.0.0.1:9002"] {
            let upd = make_gossip_update(
                &node, 5, std::sync::Arc::from(suffix),
                bytes.clone(), false, &ctx.hlc,
            );
            apply_and_notify(&ctx.kv_state, &upd);
        }

        let skill_ids = card_skill_ids(&ctx);
        assert_eq!(skill_ids.len(), 1, "two nodes with same cap must produce one skill");
    }

    #[test]
    fn tasks_get_unknown_returns_error() {
        let tasks = Arc::new(papaya::HashMap::<String, A2aTask>::new());
        let state = A2aState { task_ctx: make_ctx(), tasks };
        let result = handle_tasks_get(&state, None, None, &json!({ "id": "no-such-id" }), None);
        assert_eq!(result["error"]["code"], -32001);
    }

    /// The agent card must surface each skill's gossiped input schema as a
    /// description — tool-calling frameworks decide how to invoke from it,
    /// and an empty description left agents passing plain text to
    /// JSON-expecting skills.
    #[test]
    fn agent_card_description_renders_input_schema() {
        let kv = crate::store::KvState::new(0);
        let schema = serde_json::json!({
            "type": "object",
            "required": ["topic"],
            "properties": {
                "topic":      { "type": "string", "description": "Topic to write about" },
                "max_points": { "type": "integer" },
            },
        });
        kv.store.pin().insert(
            Arc::from("skills/llm/orchestrator/127.0.0.1:7950/input"),
            crate::store::StoreEntry {
                data:      Some(bytes::Bytes::from(serde_json::to_vec(&schema).unwrap())),
                timestamp: 1,
            },
        );
        let (desc, schema) = skill_input_description(&kv, "llm/orchestrator");
        assert!(schema.is_some(), "raw schema is exposed on the card as inputSchema");
        assert!(desc.contains("JSON object"), "tells callers the payload shape: {desc}");
        assert!(desc.contains("topic (string, required): Topic to write about"), "{desc}");
        assert!(desc.contains("max_points (integer, optional)"), "{desc}");
        // No schema on the mesh → empty description, never a panic.
        let (empty_desc, no_schema) = skill_input_description(&kv, "llm/unknown");
        assert_eq!(empty_desc, "");
        assert!(no_schema.is_none());
    }

    /// M2 Run-18 race-family sweep regression: the cleanup sweep removes only
    /// entries that are still stale at removal time — a task re-inserted with
    /// a fresh `created_at` (status update) survives the sweep.
    #[test]
    fn cleanup_sweep_evicts_stale_keeps_fresh() {
        let mk = |id: &str| Task {
            id: id.into(),
            status: TaskStatus { state: "working".into() },
            artifacts: vec![],
        };
        let tasks = Arc::new(papaya::HashMap::<String, A2aTask>::new());
        let now = Instant::now();
        let old = now.checked_sub(Duration::from_secs(600)).expect("clock supports -600s");
        tasks.pin().insert("stale".into(), A2aTask { task: mk("stale"), context_id: String::new(), generation: Generation::Legacy, created_at: old, owner: None, pending: None, #[cfg(all(feature = "gateway", feature = "tls"))] call: None });
        tasks.pin().insert("fresh".into(), A2aTask { task: mk("fresh"), context_id: String::new(), generation: Generation::Legacy, created_at: now, owner: None, pending: None, #[cfg(all(feature = "gateway", feature = "tls"))] call: None });
        evict_stale_tasks(&tasks, now);
        assert!(tasks.pin().get("stale").is_none(), "stale task evicted");
        assert!(tasks.pin().get("fresh").is_some(), "fresh task survives the sweep");
    }

    #[tokio::test]
    async fn tasks_cancel_completed_returns_error() {
        let tasks = Arc::new(papaya::HashMap::<String, A2aTask>::new());
        let task  = Task {
            id:        "t1".into(),
            status:    TaskStatus { state: "completed".into() },
            artifacts: vec![],
        };
        tasks.pin().insert("t1".into(), A2aTask { task, context_id: String::new(), generation: Generation::Legacy, created_at: Instant::now(), owner: Some("token:gw/a".into()), pending: None, #[cfg(all(feature = "gateway", feature = "tls"))] call: None });
        let state = A2aState { task_ctx: make_ctx(), tasks };
        let creator = ResolvedPrincipal { principal: "token:gw/a".into(), scopes: Vec::new(), subject_token: None };
        let result = handle_tasks_cancel(&state, Some(&creator), None, &json!({ "id": "t1" }), None).await;
        assert_eq!(result["error"]["code"], -32002);
        // The owner rule comes before the state rule: another identity, or no identity, is -32004.
        let other = ResolvedPrincipal { principal: "token:gw/b".into(), scopes: Vec::new(), subject_token: None };
        assert_eq!(handle_tasks_cancel(&state, Some(&other), None, &json!({ "id": "t1" }), None).await["error"]["code"], -32004);
        assert_eq!(handle_tasks_cancel(&state, None, None, &json!({ "id": "t1" }), None).await["error"]["code"], -32004);
        assert_eq!(handle_tasks_get(&state, None, None, &json!({ "id": "t1" }), None)["error"]["code"], -32004);
        assert_eq!(handle_tasks_get(&state, Some(&creator), None, &json!({ "id": "t1" }), None)["result"]["id"], "t1");
    }

    /// **Public `/a2a` `tasks/get` and `tasks/cancel` had no owner check.** Task ids are caller-chosen
    /// on `tasks/send`, so they are enumerable, and both methods looked an id up with no caller — any
    /// client could read another caller's completed artifact or cancel its task by naming the id. The
    /// federated half was closed in the Phase-C audit (2026-09-20); the native half was not. Now a task
    /// records the principal that created it, and `tasks/get` / `tasks/cancel` answer **only that
    /// identity**: another principal, or an anonymous caller, is refused `-32004` naming the rule, and
    /// a `tasks/send` naming an id another principal owns is refused before any dispatch. Seen failing
    /// first: the second principal read the first's task (`result.id == "t-alice"`).
    #[cfg(feature = "compliance")]
    #[tokio::test]
    async fn a_task_is_readable_and_cancellable_only_by_the_identity_that_created_it() {
        use crate::capability::Capability;
        use crate::test_util::alloc_port;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let gossip_port = alloc_port();
        let http_port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.gateway_scoped_tokens = vec![
            crate::GatewayToken::new("alice-tok", vec!["kv:read".into()]),
            crate::GatewayToken::new("bob-tok", vec!["kv:read".into()]),
        ];
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg).with_a2a());
        agent.start().await.unwrap();
        let _reg = agent.capabilities().advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
        let ran = Arc::new(AtomicUsize::new(0));
        {
            let (agent, ran) = (Arc::clone(&agent), Arc::clone(&ran));
            let mut rx = agent.service().rpc_rx("skill.invoke");
            tokio::spawn(async move {
                while let Some(req) = rx.recv().await {
                    ran.fetch_add(1, Ordering::SeqCst);
                    agent.service().rpc_respond(&req, b"dispatched".to_vec());
                }
            });
        }
        crate::agent::capability_ops::until_advertised(&agent.task_ctx, "depot", "dispatch").await;

        let http = reqwest::Client::new();
        let url = format!("http://127.0.0.1:{http_port}/a2a");
        let call = |bearer: Option<&str>, method: &str, params: serde_json::Value| {
            let (http, url, method) = (http.clone(), url.clone(), method.to_string());
            let bearer = bearer.map(str::to_owned);
            async move {
                let mut req = http.post(&url).json(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}));
                if let Some(b) = bearer {
                    req = req.bearer_auth(b);
                }
                let r = req.send().await.unwrap();
                assert_eq!(r.status(), 200, "answered as JSON-RPC");
                r.json::<serde_json::Value>().await.unwrap()
            }
        };
        let send = |id: &str| json!({
            "id": id, "skillId": "depot/dispatch",
            "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]},
        });

        let v = call(Some("alice-tok"), "tasks/send", send("t-alice")).await;
        assert_eq!(v["result"]["status"]["state"], "completed", "{v}");
        assert_eq!(ran.load(Ordering::SeqCst), 1);

        for (who, method) in [(Some("bob-tok"), "tasks/get"), (Some("bob-tok"), "tasks/cancel"), (None, "tasks/get"), (None, "tasks/cancel")] {
            let v = call(who, method, json!({"id": "t-alice"})).await;
            assert_eq!(v["error"]["code"], -32004, "{who:?} {method}: not the identity that created the task: {v}");
            assert!(v["error"]["message"].as_str().unwrap().contains("created it"), "names the rule: {v}");
        }
        // The creator reads its own task.
        let v = call(Some("alice-tok"), "tasks/get", json!({"id": "t-alice"})).await;
        assert_eq!(v["result"]["id"], "t-alice", "{v}");
        // A caller-chosen id cannot be taken over by another principal's `tasks/send`: refused before dispatch.
        let v = call(Some("bob-tok"), "tasks/send", send("t-alice")).await;
        assert_eq!(v["error"]["code"], -32004, "{v}");
        assert_eq!(ran.load(Ordering::SeqCst), 1, "nothing was dispatched for the refused send");
        let v = call(Some("alice-tok"), "tasks/get", json!({"id": "t-alice"})).await;
        assert_eq!(v["result"]["id"], "t-alice", "alice's task is still hers: {v}");

        agent.shutdown().await;
    }

    /// **#587 F5: the owner check and the insert straddled the dispatch.** Two principals sending
    /// under one new id both passed the check (nothing was stored until the reply), both dispatched,
    /// and the later reply replaced the earlier caller's task. The id is now **reserved** before the
    /// dispatch (`try_insert` of a pending task owned by the caller), so exactly one send runs; the
    /// other is refused `-32004` before anything is dispatched. Seen failing first: the skill ran
    /// twice.
    #[cfg(feature = "compliance")]
    #[tokio::test]
    async fn two_principals_racing_one_task_id_dispatch_once() {
        use crate::capability::Capability;
        use crate::test_util::alloc_port;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let gossip_port = alloc_port();
        let http_port = alloc_port();
        let mut cfg = GossipConfig::default();
        cfg.bind_port = gossip_port;
        cfg.http_port = Some(http_port);
        cfg.gateway_scoped_tokens = vec![
            crate::GatewayToken::new("alice-tok", vec!["kv:read".into()]),
            crate::GatewayToken::new("bob-tok", vec!["kv:read".into()]),
        ];
        let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip_port).unwrap(), cfg).with_a2a());
        agent.start().await.unwrap();
        let _reg = agent.capabilities().advertise_capability(Capability::new("depot", "dispatch"), Duration::from_secs(30));
        let ran = Arc::new(AtomicUsize::new(0));
        {
            let (agent, ran) = (Arc::clone(&agent), Arc::clone(&ran));
            let mut rx = agent.service().rpc_rx("skill.invoke");
            tokio::spawn(async move {
                while let Some(req) = rx.recv().await {
                    ran.fetch_add(1, Ordering::SeqCst);
                    let agent = Arc::clone(&agent);
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(300)).await;
                        agent.service().rpc_respond(&req, b"dispatched".to_vec());
                    });
                }
            });
        }
        crate::agent::capability_ops::until_advertised(&agent.task_ctx, "depot", "dispatch").await;

        let url = format!("http://127.0.0.1:{http_port}/a2a");
        let send = |bearer: &'static str| {
            let url = url.clone();
            tokio::spawn(async move {
                reqwest::Client::new().post(&url).bearer_auth(bearer)
                    .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tasks/send", "params": {
                        "id": "t-race", "skillId": "depot/dispatch",
                        "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}}}))
                    .send().await.unwrap().json::<serde_json::Value>().await.unwrap()
            })
        };
        let (a, b) = (send("alice-tok"), send("bob-tok"));
        let (a, b) = (a.await.unwrap(), b.await.unwrap());
        let completed = [&a, &b].iter().filter(|v| v["result"]["status"]["state"] == "completed").count();
        let refused = [&a, &b].iter().filter(|v| v["error"]["code"] == -32004).count();
        assert_eq!((completed, refused), (1, 1), "exactly one send runs, the other is refused: {a} / {b}");
        assert_eq!(ran.load(Ordering::SeqCst), 1, "the skill ran once");
        agent.shutdown().await;
    }
}
