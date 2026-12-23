//! Wedge ② — fleet-reasoning traces on the event-log overlay.
//!
//! Trace records ride `kv().append(…)`, gossip-replicated and HLC-ordered, so a run's
//! causal story is replayable from **any** node, not just the one that reasoned.
//! (`EventRing`/`/gateway/explain` are `pub(crate)` in core; the log overlay is the
//! public-API path, and this crate mounts its own `/gateway/reason/trace/{run_id}`.)
//!
//! **One substream per writer** — `reason/{run_id}/{node}` (KV keys
//! `log/reason/{run_id}/{node}/{hlc:016x}`), merged on HLC at replay. A single shared
//! stream cannot host multiple writers: the HLC packs 48-bit milliseconds + a 16-bit
//! *per-node* logical counter, so two nodes appending in the same millisecond both mint
//! `(ms, 0)` — identical keys, and LWW silently drops a record. Per-node substreams
//! restore key uniqueness (`append` is monotonic per node) while the merged replay
//! stays HLC-ordered; equal-stamp events across nodes are concurrent by definition and
//! tie-break on node id for determinism.
//!
//! Records are compact JSON `{"node","kind","detail"}` — the HLC comes from the log key
//! on replay, never duplicated into the value. Keep `detail` small: every record is a
//! size-gated KV write that floods the fleet; payloads belong in the blob tier.

use std::fmt;
use std::sync::Arc;

use mycelium::{GossipAgent, NodeId};
use serde::{Deserialize, Serialize};
use serde_json::json;

/// The most bytes a run id may carry: it is a log-stream segment repeated in every record's key
/// (and a 10 KiB id was written as given before post-360 row H).
pub const MAX_RUN_ID_BYTES: usize = 128;

/// Why a run id was refused. A run id is **one bounded path segment**: non-empty, at most
/// [`MAX_RUN_ID_BYTES`] bytes, ASCII letters and digits and `- _ . : @ +`, and not `.` or `..`.
///
/// The stream is `reason/{run_id}/{node}`, so a run id carrying `/` wrote into **another run's
/// prefix** — a recorder for `victim/x` landed under `log/reason/victim/`, and `replay("victim")`
/// (and `anchor`, which seals what replay returns) carried the injected event as the victim's own.
/// Every door that takes a caller-chosen id validates it before it is used ([`validate_run_id`]).
///
/// **Validated, not owned.** A run id names a run; nothing records who started it, so any caller able
/// to record (`llm:invoke` at the gateway) can append to any valid run id — a trace is what was written
/// under a name, not proof of whose run it was.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunIdError {
    /// An empty id names no run.
    Empty,
    /// More than [`MAX_RUN_ID_BYTES`] bytes.
    TooLong { len: usize },
    /// A character outside the segment alphabet — `/` and whitespace among them.
    BadChar(char),
    /// `.` or `..`: path-shaped, and never a run.
    Reserved,
}

impl fmt::Display for RunIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("run id is empty"),
            Self::TooLong { len } => write!(f, "run id is {len} bytes; the most is {MAX_RUN_ID_BYTES}"),
            Self::BadChar(c) => write!(f, "run id carries {c:?}; one segment of ASCII letters, digits and - _ . : @ +"),
            Self::Reserved => f.write_str("run id is `.` or `..`"),
        }
    }
}
impl std::error::Error for RunIdError {}

/// Check a run id is one bounded segment (see [`RunIdError`]). Pure; the one rule every door applies.
pub fn validate_run_id(run_id: &str) -> Result<(), RunIdError> {
    if run_id.is_empty() {
        return Err(RunIdError::Empty);
    }
    if run_id.len() > MAX_RUN_ID_BYTES {
        return Err(RunIdError::TooLong { len: run_id.len() });
    }
    if run_id == "." || run_id == ".." {
        return Err(RunIdError::Reserved);
    }
    match run_id.chars().find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '@' | '+'))) {
        Some(c) => Err(RunIdError::BadChar(c)),
        None => Ok(()),
    }
}

/// Records reasoning events into this node's substream of run `run_id`
/// (`reason/{run_id}/{node}` — see the module doc for why substreams).
///
/// Stateless — each `record` is one KV append; clone-cheap, no locks, safe to share
/// across the tasks of a run.
#[derive(Clone)]
pub struct TraceRecorder {
    agent: Arc<GossipAgent>,
    run_id: String,
}

/// The on-wire record value (`hlc` lives in the log key).
#[derive(Serialize, Deserialize)]
struct RecordValue {
    node: String,
    kind: String,
    detail: serde_json::Value,
}

/// One replayed trace event, HLC-ordered within its run.
#[derive(Debug, Clone)]
pub struct TraceEvent {
    pub hlc: u64,
    pub node: String,
    pub kind: String,
    pub detail: serde_json::Value,
}

impl TraceRecorder {
    /// A recorder for `run_id`, which must be one bounded segment ([`validate_run_id`]) — refused by
    /// name before anything is written, since the id is a segment of every record's key.
    pub fn new(agent: Arc<GossipAgent>, run_id: impl Into<String>) -> Result<Self, RunIdError> {
        let run_id = run_id.into();
        validate_run_id(&run_id)?;
        Ok(Self { agent, run_id })
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Append one event to this node's substream; returns its HLC (the replay cursor).
    pub fn record(&self, kind: &str, detail: serde_json::Value) -> u64 {
        let node = self.agent.node_id().to_string();
        let value = RecordValue { node: node.clone(), kind: kind.to_string(), detail };
        let bytes = serde_json::to_vec(&value).unwrap_or_default();
        self.agent.kv().append(&format!("reason/{}/{node}", self.run_id), bytes)
    }

    /// A routing decision — candidate scores and the chosen provider (wedge ①, recorded once per call).
    pub fn route(&self, model: &str, candidates: &[(NodeId, f32)], chosen: &NodeId) -> u64 {
        self.record(
            "route",
            json!({
                "model": model,
                // `score` = pheromone fill + local reservations (route.rs module doc);
                // was `fill` before 2026-09-04, when the rank was fill alone.
                "candidates": candidates.iter()
                    .map(|(n, score)| json!({ "node": n.to_string(), "score": score }))
                    .collect::<Vec<_>>(),
                "chosen": chosen.to_string(),
            }),
        )
    }

    /// One inference attempt against one provider (wedge ①, recorded per attempt).
    pub fn llm_call(
        &self,
        provider: &NodeId,
        ok: bool,
        tokens: u32,
        duration_ms: u64,
        error: Option<&str>,
    ) -> u64 {
        self.record(
            "llm_call",
            json!({
                "provider": provider.to_string(),
                "ok": ok,
                "tokens": tokens,
                "duration_ms": duration_ms,
                "error": error,
            }),
        )
    }

    /// A tool invocation by the reasoning agent.
    pub fn tool_call(&self, name: &str, ok: bool) -> u64 {
        self.record("tool_call", json!({ "name": name, "ok": ok }))
    }

    /// A thread resumed after awaiting its model dependency (wedge ③).
    pub fn resume(&self, model: &str, waited_ms: u64, providers: &[NodeId]) -> u64 {
        self.record(
            "resume",
            json!({
                "model": model,
                "waited_ms": waited_ms,
                "providers": providers.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
            }),
        )
    }

    /// Seal the replayed trace's chained SHA-256 into this node's WS2 audit chain.
    ///
    /// Anchoring requires a TLS identity (audit records are Ed25519-signed) — a node
    /// without `GossipConfig::tls` gets `GossipError::InvalidField`, as does one whose
    /// store did not keep the sealed record (its live-entry cap `max_store_entries`, or
    /// a newer value at the key; `GossipAgent::audit`). The digest is [`trace_digest`] over
    /// the records **as stored** ([`TraceDigestForm::Raw`], #933), named in the sealed detail
    /// as `"form":"raw"`: no canonical form, so nothing another writer appends to the run can
    /// make it un-anchorable, and no two different records hash alike. Verification is
    /// [`verify_anchor`]: replay the run, rehash in the form the sealed record names, and
    /// compare.
    #[cfg(feature = "compliance")]
    pub fn anchor(&self) -> Result<[u8; 32], mycelium::GossipError> {
        let records = replay_records(&self.agent, &self.run_id);
        let chain = digest_records(&records, TraceDigestForm::Raw);
        self.agent.audit(
            mycelium::AuditAction::Invoke,
            ANCHOR_PRINCIPAL,
            format!("reason/{}", self.run_id),
            mycelium::AuditOutcome::Success,
            Some(json!({ "events": records.len(), "sha256": hex(&chain), "form": "raw" }).to_string()),
        )
    }
}

/// The principal an anchor's audit record names.
#[cfg(feature = "compliance")]
const ANCHOR_PRINCIPAL: &str = "mycelium-reason";

#[cfg(feature = "compliance")]
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a trace digest is computed over (#933, `deprecations.md` §248).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceDigestForm {
    /// Each replayed record **as stored** — its KV key (which carries the run, the writer's substream, the HLC and the
    /// salt) and its value bytes as written and replicated, each length-prefixed (`u32` big-endian). No canonical form,
    /// so no formatter change moves it, no value is refused, and a record rewritten in any byte (`2` as `2.0`) no
    /// longer matches. What `TraceRecorder::anchor` (`compliance`) seals from mycelium-reason 0.13.0.
    Raw,
    /// `serde_json::to_vec` of `{"detail","hlc","kind","node"}` re-rendered from the parsed record, the HLC as a JSON
    /// number: what an anchor sealed by mycelium-reason 0.12.x and earlier covers (its detail names no form). An
    /// anchor sealed under serde_json older than 1.0.157 over a float of 1e16 or more does not reproduce (§201).
    Legacy,
}

/// The chained SHA-256 of run `run_id` as `agent` replays it ([`replay`]), in `form`:
/// `chain = SHA-256(chain ‖ bytes(record))` over the records in replay (HLC) order, from 32 zero bytes.
pub fn trace_digest(agent: &GossipAgent, run_id: &str, form: TraceDigestForm) -> [u8; 32] {
    digest_records(&replay_records(agent, run_id), form)
}

fn digest_records(records: &[(TraceEvent, Arc<str>, bytes::Bytes)], form: TraceDigestForm) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut chain = [0u8; 32];
    for (e, key, value) in records {
        let mut h = Sha256::new();
        h.update(chain);
        match form {
            TraceDigestForm::Raw => {
                h.update((key.len() as u32).to_be_bytes());
                h.update(key.as_bytes());
                h.update((value.len() as u32).to_be_bytes());
                h.update(value);
            }
            TraceDigestForm::Legacy => h.update(
                serde_json::to_vec(&json!({ "hlc": e.hlc, "node": e.node, "kind": e.kind, "detail": e.detail })).unwrap_or_default(),
            ),
        }
        chain = h.finalize().into();
    }
    chain
}

/// Why [`verify_anchor`] did not confirm a run against its anchor.
#[cfg(feature = "compliance")]
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnchorVerifyError {
    /// `node`'s audit stream holds no **verified** anchor record for the run — none sealed, or none whose signature
    /// verifies under the keys this node trusts for `node` (a planted or altered record is not read).
    NoAnchor,
    /// The anchor names a form this build does not know.
    UnknownForm(String),
    /// The replayed run does not rehash in the form named to the sealed digest: an event was changed, removed or
    /// added since it was sealed (or this node's view of the run is not yet complete).
    Mismatch {
        /// The form the sealed record names.
        form: TraceDigestForm,
        /// How many events the replay held.
        events: usize,
    },
}

#[cfg(feature = "compliance")]
impl fmt::Display for AnchorVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAnchor => f.write_str("no verified anchor record for the run"),
            Self::UnknownForm(form) => write!(f, "the anchor names an unknown digest form {form:?}"),
            Self::Mismatch { form, events } => write!(f, "the replayed run ({events} events) does not rehash to the sealed digest ({form:?} form)"),
        }
    }
}
#[cfg(feature = "compliance")]
impl std::error::Error for AnchorVerifyError {}

/// An anchor's sealed detail, `{"events": n, "sha256": "<64 hex>"[, "form": "…"]}`; `None` for any other detail.
#[cfg(feature = "compliance")]
fn anchor_detail(detail: Option<&str>) -> Option<(String, u64, Option<serde_json::Value>)> {
    let d: serde_json::Value = serde_json::from_str(detail?).ok()?;
    let sha = d.get("sha256")?.as_str()?;
    let events = d.get("events")?.as_u64()?;
    (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| (sha.to_string(), events, d.get("form").cloned()))
}

/// The anchor a run verified against ([`verify_anchor`]): which sealed record matched, so a caller can compare it with
/// the anchor it expects — the latest it sealed, or a count of events it knows of.
#[cfg(feature = "compliance")]
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerifiedAnchor {
    /// The form the anchor names and the run was rehashed in.
    pub form: TraceDigestForm,
    /// The anchor record's seq in `node`'s audit stream.
    pub seq: u64,
    /// The anchor record's HLC at sealing (packed).
    pub hlc: u64,
    /// How many events the anchor sealed — and the replay held, since they matched.
    pub events: u64,
}

/// **Check a run against the latest anchor `node` sealed for it** (#933). `node`'s audit stream is read **once**
/// ([`GossipAgent::audit_stream`], which reads a record only at the seq it signs and only if it names `node`); the
/// anchor is the latest record there that is `node`'s own — its signature verifies under the keys this node trusts
/// for `node` ([`GossipAgent::trusted_identity_keys`]) — and is an anchor: principal `mycelium-reason`, target
/// `reason/{run_id}`, `Invoke`, `Success`, and an anchor's detail. The record is checked by its own signature, which
/// covers its seq and detail; its chain link is not needed for this decision, so an earlier slot lost or tombstoned
/// does not hide it. A record that fails the signature (a planted or altered one) is not read. Any other record at
/// that target (a denial another component sealed, an application's record) is skipped, not mistaken for the anchor.
/// The form it names (`"form":"raw"`, or none for an anchor sealed by mycelium-reason 0.12.x and earlier:
/// [`TraceDigestForm::Legacy`]) is the sealer's, not a caller's. The run is replayed from this node's view and
/// rehashed ([`trace_digest`]) in that form. A run extended after its anchor does not match it; anchor again.
///
/// **A deleted newer anchor falls back to the latest remaining one**: a member that tombstones the newest anchor and
/// the events after the one before it leaves a shortened run that verifies against that older anchor (the audit
/// chain's truncation is not detected: `docs/operations/what-is-proven.md`, "A truncated audit chain is detected").
/// So `Ok` names the anchor that matched ([`VerifiedAnchor`]: its seq, HLC and event count); compare it with the one
/// you expect.
#[cfg(feature = "compliance")]
pub fn verify_anchor(agent: &GossipAgent, node: &NodeId, run_id: &str) -> Result<VerifiedAnchor, AnchorVerifyError> {
    let target = format!("reason/{run_id}");
    let keys = agent.trusted_identity_keys(node);
    let (seq, hlc, (sealed, events, form)) = agent
        .audit_stream(node)
        .iter()
        .rev()
        .filter(|r| {
            r.record.node_id == *node
                && r.verify_any(&keys)
                && r.record.principal == ANCHOR_PRINCIPAL
                && r.record.target == target
                && r.record.action == mycelium::AuditAction::Invoke
                && r.record.outcome == mycelium::AuditOutcome::Success
        })
        .find_map(|r| anchor_detail(r.record.detail.as_deref()).map(|d| (r.record.seq, r.record.hlc, d)))
        .ok_or(AnchorVerifyError::NoAnchor)?;
    let form = match form {
        None => TraceDigestForm::Legacy,
        Some(v) if v.as_str() == Some("raw") => TraceDigestForm::Raw,
        Some(v) => return Err(AnchorVerifyError::UnknownForm(v.to_string())),
    };
    let records = replay_records(agent, run_id);
    if hex(&digest_records(&records, form)) == sealed {
        Ok(VerifiedAnchor { form, seq, hlc, events })
    } else {
        Err(AnchorVerifyError::Mismatch { form, events: records.len() })
    }
}

/// Replay a run's full trace from the local KV view: every node's substream, merged
/// and HLC-ordered (ties break on node id — equal stamps are concurrent events).
/// Tolerant of undecodable entries (a foreign writer, a truncated record): skipped
/// with a warning, never a panic — replay is a read path.
///
/// Reads only keys of the one shape a recorder writes under the run — `{node}/{hlc:016x}/{salt}` —
/// so a record written under a deeper id (`{run_id}/x`, by a writer that bypassed
/// [`validate_run_id`] with a raw append) is another run's record and is skipped, with a warning.
/// An id that is not one bounded segment replays nothing: no recorder could have written under it.
pub fn replay(agent: &GossipAgent, run_id: &str) -> Vec<TraceEvent> {
    replay_records(agent, run_id).into_iter().map(|(e, _, _)| e).collect()
}

/// [`replay`]'s records with the KV key and the value bytes each was decoded from, as stored — what
/// [`TraceDigestForm::Raw`] hashes. One selection and one order for every reader.
fn replay_records(agent: &GossipAgent, run_id: &str) -> Vec<(TraceEvent, Arc<str>, bytes::Bytes)> {
    if let Err(e) = validate_run_id(run_id) {
        tracing::warn!(run_id, error = %e, "trace replay refused: no recorder writes under such an id");
        return Vec::new();
    }
    // `kv().append`'s on-disk key contract is `log/{stream}/{hlc:016x}/{node}` — it salts the key
    // with the appending node id so two nodes appending in the same millisecond don't collide under
    // LWW (core audit 2026-07-15, BUG 4). Our stream is `reason/{run_id}/{node}`, so the full key is
    // `log/reason/{run_id}/{node}/{hlc:016x}/{node}` and the HLC is the **second-to-last** segment,
    // not the last. (Before the salt it was the last segment; a stale `rsplit().next()` here read the
    // node salt as the HLC, `from_str_radix` failed, and every trace event was dropped → empty replay.)
    let prefix = format!("log/reason/{run_id}/");
    let mut events: Vec<(TraceEvent, Arc<str>, bytes::Bytes)> = agent
        .kv()
        .scan_prefix(&prefix)
        .into_iter()
        .filter_map(|(key, value)| {
            let k: &str = &key;
            let mut segments = k.strip_prefix(prefix.as_str())?.split('/');
            let (_node, hlc_hex, _salt) = (segments.next()?, segments.next()?, segments.next()?);
            if segments.next().is_some() {
                tracing::warn!(run_id, %key, "skipping a trace key written under a deeper run id — not this run's record");
                return None;
            }
            let Ok(hlc) = u64::from_str_radix(hlc_hex, 16) else {
                tracing::warn!(run_id, %key, "skipping trace key with a non-HLC suffix");
                return None;
            };
            match serde_json::from_slice::<RecordValue>(&value) {
                Ok(v) => Some((TraceEvent { hlc, node: v.node, kind: v.kind, detail: v.detail }, key, value)),
                Err(e) => {
                    tracing::warn!(run_id, hlc, error = %e, "skipping undecodable trace record");
                    None
                }
            }
        })
        .collect();
    // HLC, then node id (equal stamps are concurrent), then the key: a total order every node agrees on, so the raw
    // digest does not depend on scan order when one writer's two records share a stamp.
    events.sort_by(|(a, ka, _), (b, kb, _)| a.hlc.cmp(&b.hlc).then_with(|| a.node.cmp(&b.node)).then_with(|| ka.cmp(kb)));
    events
}

/// One human line per event — the same shape as the core's explain narrative:
/// `[hlc N] {node} — {gloss} ({key detail})`, with typed glosses and a raw fallback.
pub fn narrate(events: &[TraceEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| {
            let gloss = match e.kind.as_str() {
                "route" => format!(
                    "routed {} → {} ({} candidate(s))",
                    e.detail["model"].as_str().unwrap_or("?"),
                    e.detail["chosen"].as_str().unwrap_or("?"),
                    e.detail["candidates"].as_array().map(Vec::len).unwrap_or(0),
                ),
                "llm_call" => {
                    let provider = e.detail["provider"].as_str().unwrap_or("?");
                    if e.detail["ok"].as_bool().unwrap_or(false) {
                        format!(
                            "llm call ok on {provider} ({} tokens, {} ms)",
                            e.detail["tokens"].as_u64().unwrap_or(0),
                            e.detail["duration_ms"].as_u64().unwrap_or(0),
                        )
                    } else {
                        format!(
                            "llm call failed on {provider} ({})",
                            e.detail["error"].as_str().unwrap_or("unknown error"),
                        )
                    }
                }
                "tool_call" => format!(
                    "tool {} ({})",
                    e.detail["name"].as_str().unwrap_or("?"),
                    if e.detail["ok"].as_bool().unwrap_or(false) { "ok" } else { "failed" },
                ),
                "resume" => format!(
                    "resumed with {} (waited {} ms, {} provider(s))",
                    e.detail["model"].as_str().unwrap_or("?"),
                    e.detail["waited_ms"].as_u64().unwrap_or(0),
                    e.detail["providers"].as_array().map(Vec::len).unwrap_or(0),
                ),
                other => format!("{other} ({})", e.detail),
            };
            format!("[hlc {}] {} — {}", e.hlc, e.node, gloss)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Post-360 row H: a run id is one bounded segment, refused by name otherwise.
    #[test]
    fn a_run_id_is_one_non_empty_bounded_segment() {
        assert_eq!(validate_run_id("surplus-run-1"), Ok(()));
        assert_eq!(validate_run_id("reheal-llama3:8b"), Ok(()));
        assert_eq!(validate_run_id("thread_1.step+2@x"), Ok(()));
        assert_eq!(validate_run_id(&"x".repeat(MAX_RUN_ID_BYTES)), Ok(()), "exactly the bound is allowed");
        assert_eq!(validate_run_id(""), Err(RunIdError::Empty));
        assert_eq!(validate_run_id("victim/x"), Err(RunIdError::BadChar('/')));
        assert_eq!(validate_run_id("/victim"), Err(RunIdError::BadChar('/')));
        assert_eq!(validate_run_id(".."), Err(RunIdError::Reserved));
        assert_eq!(validate_run_id("."), Err(RunIdError::Reserved));
        assert_eq!(validate_run_id("a b"), Err(RunIdError::BadChar(' ')));
        assert_eq!(validate_run_id("a\n"), Err(RunIdError::BadChar('\n')));
        assert_eq!(validate_run_id("ü"), Err(RunIdError::BadChar('ü')));
        assert_eq!(validate_run_id(&"x".repeat(10 * 1024)), Err(RunIdError::TooLong { len: 10 * 1024 }));
        assert_eq!(validate_run_id(&"x".repeat(MAX_RUN_ID_BYTES + 1)), Err(RunIdError::TooLong { len: MAX_RUN_ID_BYTES + 1 }));
    }

    fn ev(hlc: u64, kind: &str, detail: serde_json::Value) -> TraceEvent {
        TraceEvent { hlc, node: "127.0.0.1:9000".into(), kind: kind.into(), detail }
    }

    #[test]
    fn narrate_typed_glosses() {
        let events = vec![
            ev(1, "route", json!({ "model": "fable-mini", "chosen": "127.0.0.1:9001",
                "candidates": [{ "node": "127.0.0.1:9001", "score": 0.0 }] })),
            ev(2, "llm_call", json!({ "provider": "127.0.0.1:9001", "ok": true,
                "tokens": 42, "duration_ms": 12, "error": null })),
            ev(3, "llm_call", json!({ "provider": "127.0.0.1:9002", "ok": false,
                "tokens": 0, "duration_ms": 0, "error": "rpc timeout" })),
            ev(4, "tool_call", json!({ "name": "demand-forecast", "ok": true })),
            ev(5, "resume", json!({ "model": "fable-mini", "waited_ms": 900,
                "providers": ["127.0.0.1:9001"] })),
            ev(6, "custom", json!({ "x": 1 })),
        ];
        let lines = narrate(&events);
        assert_eq!(lines.len(), 6);
        assert!(lines[0].contains("routed fable-mini → 127.0.0.1:9001 (1 candidate(s))"));
        assert!(lines[1].contains("llm call ok on 127.0.0.1:9001 (42 tokens, 12 ms)"));
        assert!(lines[2].contains("llm call failed on 127.0.0.1:9002 (rpc timeout)"));
        assert!(lines[3].contains("tool demand-forecast (ok)"));
        assert!(lines[4].contains("resumed with fable-mini (waited 900 ms, 1 provider(s))"));
        assert!(lines[5].starts_with("[hlc 6] 127.0.0.1:9000 — custom ("));
    }

    /// **The raw trace digest is pinned, and the legacy one is today's bytes** (#933). The raw form hashes each record's
    /// key and value bytes, length-prefixed, as stored; the expected chain is computed here from the literal bytes, not
    /// by the code under test. Two records that differ in one byte (`2` against `2.0`, neighbouring HLCs) hash apart.
    #[test]
    fn the_raw_trace_digest_is_pinned() {
        use sha2::{Digest, Sha256};
        let rec = |hlc: u64, kind: &str, value: &'static str| {
            let v: RecordValue = serde_json::from_str(value).unwrap();
            let key: Arc<str> = Arc::from(format!("log/reason/r/127.0.0.1:9000/{hlc:016x}/127.0.0.1:9000").as_str());
            (TraceEvent { hlc, node: v.node, kind: kind.into(), detail: v.detail }, key, bytes::Bytes::from_static(value.as_bytes()))
        };
        let a = r#"{"node":"127.0.0.1:9000","kind":"llm_call","detail":{"tokens":2,"budget":1e16}}"#;
        let b = r#"{"node":"127.0.0.1:9000","kind":"tool_call","detail":{"name":"t","ok":true}}"#;
        let records = vec![rec(0x0187_0000_0000_0001, "llm_call", a), rec(0x0187_0000_0000_0002, "tool_call", b)];
        let mut raw = [0u8; 32];
        for (key, value) in [
            ("log/reason/r/127.0.0.1:9000/0187000000000001/127.0.0.1:9000", a),
            ("log/reason/r/127.0.0.1:9000/0187000000000002/127.0.0.1:9000", b),
        ] {
            raw = Sha256::new()
                .chain_update(raw)
                .chain_update((key.len() as u32).to_be_bytes())
                .chain_update(key)
                .chain_update((value.len() as u32).to_be_bytes())
                .chain_update(value)
                .finalize()
                .into();
        }
        assert_eq!(digest_records(&records, TraceDigestForm::Raw), raw);
        let mut legacy = [0u8; 32];
        for bytes in [
            r#"{"detail":{"budget":1e+16,"tokens":2},"hlc":110056715893866497,"kind":"llm_call","node":"127.0.0.1:9000"}"#,
            r#"{"detail":{"name":"t","ok":true},"hlc":110056715893866498,"kind":"tool_call","node":"127.0.0.1:9000"}"#,
        ] {
            legacy = Sha256::new().chain_update(legacy).chain_update(bytes).finalize().into();
        }
        assert_eq!(digest_records(&records, TraceDigestForm::Legacy), legacy, "the legacy form is the 0.12.x bytes");
        let float = [rec(0x0187_0000_0000_0001, "llm_call", r#"{"node":"127.0.0.1:9000","kind":"llm_call","detail":{"tokens":2.0,"budget":1e16}}"#)];
        assert_ne!(digest_records(&records[..1], TraceDigestForm::Raw), digest_records(&float, TraceDigestForm::Raw), "2 and 2.0 hashed alike");
        let next = [rec(0x0187_0000_0000_0002, "llm_call", a)];
        assert_ne!(digest_records(&records[..1], TraceDigestForm::Raw), digest_records(&next, TraceDigestForm::Raw), "neighbouring HLCs hashed alike");
        let unsafe_id = [rec(1, "k", r#"{"node":"n","kind":"k","detail":{"id":9007199254740993}}"#)];
        let _ = digest_records(&unsafe_id, TraceDigestForm::Raw); // no value is refused
    }

    #[test]
    fn record_value_json_tolerance() {
        // A well-formed value decodes…
        let ok: Result<RecordValue, _> =
            serde_json::from_slice(br#"{"node":"n","kind":"k","detail":{"a":1}}"#);
        assert!(ok.is_ok());
        // …and the malformed shapes replay() must skip do fail, not panic.
        for bad in [&b"not json"[..], br#"{"kind":"k"}"#, br#"[1,2,3]"#] {
            assert!(serde_json::from_slice::<RecordValue>(bad).is_err());
        }
    }
}

/// The anchor round trip on a TLS node (#933): sealed in the JCS form and verified from the sealed record.
#[cfg(all(test, feature = "compliance"))]
mod anchor_tests {
    use super::*;
    use std::time::Duration;

    async fn tls_agent() -> (Arc<GossipAgent>, std::path::PathBuf) {
        let port = mycelium::test_util::alloc_port();
        let id = NodeId::new("127.0.0.1", port).unwrap();
        let cert_dir = std::env::temp_dir().join(format!("myc-reason-anchor-{port}"));
        let _ = std::fs::remove_dir_all(&cert_dir);
        let mut cfg = mycelium::GossipConfig::default();
        cfg.bind_port = port;
        cfg.tls = Some({
            let mut tls = mycelium::config::TlsConfig::default();
            tls.auto_cert_dir = cert_dir.clone();
            tls
        });
        let agent = Arc::new(GossipAgent::new(id, cfg));
        agent.start().await.unwrap();
        (agent, cert_dir)
    }

    fn record_divergent_run(rec: &TraceRecorder) {
        rec.record("llm_call", json!({"tokens": 2.0, "budget": 1e16, "rate": 1e15}));
        rec.record("tool_call", json!({"name": "forecast", "ok": true}));
    }

    /// **An anchor verifies against the run it sealed, in the form it names, and not once the run changes.**
    #[tokio::test]
    async fn an_anchor_verifies_from_its_sealed_record() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "raw-run").unwrap();
        record_divergent_run(&rec);
        rec.anchor().expect("anchored");
        let sealed = agent.audit_stream(&me).into_iter().rev().find(|r| r.record.target == "reason/raw-run").unwrap();
        let detail: serde_json::Value = serde_json::from_str(sealed.record.detail.as_deref().unwrap()).unwrap();
        assert_eq!(detail["form"], "raw", "the sealed detail names its form");
        assert_eq!(verify_anchor(&agent, &me, "raw-run").map(|a| (a.form, a.seq, a.hlc, a.events)), Ok((TraceDigestForm::Raw, sealed.record.seq, sealed.record.hlc, 2)));
        rec.record("tool_call", json!({"name": "late", "ok": true}));
        let changed = verify_anchor(&agent, &me, "raw-run");
        assert!(matches!(changed, Err(AnchorVerifyError::Mismatch { form: TraceDigestForm::Raw, events: 3 })), "{changed:?}");
        assert_eq!(verify_anchor(&agent, &me, "no-such-run"), Err(AnchorVerifyError::NoAnchor));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    /// **Another writer's event does not make a run un-anchorable, and a rewritten event fails** (#933's review, M1).
    /// A run is unowned: any writer to `log/reason/{run}/` can append an event holding an integer beyond 2^53, which a
    /// canonical form refuses. The anchor hashes the records as stored, so it anchors and verifies; a record rewritten
    /// in place — including `2` to `2.0`, which RFC 8785 writes alike — no longer matches. Seen failing first on
    /// 2eea9d9f: `anchor()` refused the run.
    #[tokio::test]
    async fn an_injected_event_still_anchors_and_a_rewritten_one_fails() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "open-run").unwrap();
        rec.record("tool_call", json!({"slots": 2, "ok": true}));
        // Another writer's substream, written raw.
        let _ = agent.kv().set("log/reason/open-run/127.0.0.1:1/0187000000000009/127.0.0.1:1", br#"{"node":"127.0.0.1:1","kind":"x","detail":{"id":9007199254740993}}"#.to_vec());
        rec.anchor().expect("a run holding another writer's unsafe integer anchors");
        let verified = verify_anchor(&agent, &me, "open-run");
        let key = agent.kv().scan_prefix("log/reason/open-run/").into_iter().map(|(k, _)| k).find(|k| k.contains(&me.to_string())).unwrap();
        let value = agent.kv().get(&key).unwrap();
        let rewritten = String::from_utf8(value.to_vec()).unwrap().replace(r#""slots":2"#, r#""slots":2.0"#);
        assert_ne!(rewritten.as_bytes(), &value[..], "the rewrite changed the record");
        let _ = agent.kv().set(key.to_string(), rewritten.into_bytes());
        let after = verify_anchor(&agent, &me, "open-run");
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert!(verified.is_ok(), "{verified:?}");
        assert!(matches!(after, Err(AnchorVerifyError::Mismatch { .. })), "a record rewritten 2 -> 2.0 still verified: {after:?}");
    }

    /// **An anchor sealed by 2.44 — no `form`, the legacy bytes — still verifies** (#933). Seen failing with
    /// `verify_anchor` planted to read every anchor as JCS.
    #[tokio::test]
    async fn a_legacy_anchor_verifies_by_the_legacy_rehash() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "legacy-run").unwrap();
        record_divergent_run(&rec);
        let events = replay(&agent, "legacy-run");
        let legacy = trace_digest(&agent, "legacy-run", TraceDigestForm::Legacy);
        assert_ne!(legacy, trace_digest(&agent, "legacy-run", TraceDigestForm::Raw), "the forms differ for this run");
        // What 2.44's `anchor` sealed.
        agent
            .audit(
                mycelium::AuditAction::Invoke,
                ANCHOR_PRINCIPAL,
                "reason/legacy-run",
                mycelium::AuditOutcome::Success,
                Some(json!({ "events": events.len(), "sha256": hex(&legacy) }).to_string()),
            )
            .unwrap();
        assert_eq!(verify_anchor(&agent, &me, "legacy-run").map(|a| a.form), Ok(TraceDigestForm::Legacy));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    /// **The form is read from the verified record, not trusted from the store** (#933's critique). A sealed anchor
    /// rewritten in place with its `form` removed no longer verifies as the node's record, so it is not read: the run
    /// has no verified anchor. Seen failing with `verify_anchor` planted to read unverified records too.
    #[tokio::test]
    async fn a_rewritten_anchor_record_is_not_read() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "tamper-run").unwrap();
        record_divergent_run(&rec);
        rec.anchor().expect("anchored");
        let mut sealed = agent.audit_stream(&me).into_iter().rev().find(|r| r.record.target == "reason/tamper-run").unwrap();
        let events = replay(&agent, "tamper-run");
        let legacy = trace_digest(&agent, "tamper-run", TraceDigestForm::Legacy);
        sealed.record.detail = Some(json!({ "events": events.len(), "sha256": hex(&legacy) }).to_string());
        let _ = agent.kv().set(mycelium::audit_key(&me, sealed.record.seq), sealed.encode().to_vec());
        assert_eq!(verify_anchor(&agent, &me, "tamper-run"), Err(AnchorVerifyError::NoAnchor), "a rewritten anchor record was read");
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
    }

    /// **A lost or tombstoned earlier audit slot does not hide the anchor** (#933's review, round 2). The anchor record is
    /// checked by its own signature under the node's trusted keys; the chain link is not needed for this decision. Read
    /// as one chain from the stream's first record (`verify_linked` sees no store, so it crosses no gap), one deleted
    /// earlier record marked every later one unverified. Seen failing first on 7f3e387c: `NoAnchor`.
    #[tokio::test]
    async fn a_tombstoned_earlier_audit_record_does_not_hide_the_anchor() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        for i in 0..2 {
            agent.audit(mycelium::AuditAction::Invoke, "app", format!("app/{i}"), mycelium::AuditOutcome::Success, None).unwrap();
        }
        let rec = TraceRecorder::new(agent.clone(), "gap-run").unwrap();
        record_divergent_run(&rec);
        rec.anchor().expect("anchored");
        let app = agent.audit_stream(&me).into_iter().find(|r| r.record.target == "app/1").unwrap();
        assert!(agent.kv().delete(mycelium::audit_key(&me, app.record.seq)));
        let verified = verify_anchor(&agent, &me, "gap-run").map(|a| a.form);
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(verified, Ok(TraceDigestForm::Raw), "a tombstoned earlier slot hid the anchor");
    }

    /// **A forged anchor-shaped record is not read, and a moved copy of an older anchor is not taken for a newer one**
    /// (#933's review, round 2). A member can write any audit slot: an anchor-shaped record later than the real anchor,
    /// naming the legacy form and the run's legacy digest, with a signature that does not verify, is skipped; a genuine
    /// older anchor copied into a later slot names its own signed seq, which is not that slot's
    /// (`GossipAgent::audit_stream` reads a record only at the seq it signs), so it is not read there.
    #[tokio::test]
    async fn a_forged_or_moved_anchor_record_is_not_read() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "forge-run").unwrap();
        record_divergent_run(&rec);
        rec.anchor().expect("first anchor");
        let older = agent.audit_stream(&me).into_iter().rev().find(|r| r.record.target == "reason/forge-run").unwrap();
        rec.record("tool_call", json!({"name": "later", "ok": true}));
        rec.anchor().expect("second anchor");
        let newer = agent.audit_stream(&me).into_iter().rev().find(|r| r.record.target == "reason/forge-run").unwrap();
        // A moved copy of the older anchor in the slot after the newer one.
        let _ = agent.kv().set(mycelium::audit_key(&me, newer.record.seq + 1), older.encode().to_vec());
        // A forged anchor-shaped record two slots later: the legacy form, the run's legacy digest, a bad signature.
        let mut forged = newer.clone();
        forged.record.seq = newer.record.seq + 2;
        let legacy = trace_digest(&agent, "forge-run", TraceDigestForm::Legacy);
        forged.record.detail = Some(json!({ "events": 3, "sha256": hex(&legacy) }).to_string());
        forged.sig = vec![0u8; 64];
        let _ = agent.kv().set(mycelium::audit_key(&me, forged.record.seq), forged.encode().to_vec());
        let verified = verify_anchor(&agent, &me, "forge-run").map(|a| (a.form, a.seq));
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(verified, Ok((TraceDigestForm::Raw, newer.record.seq)), "a forged or moved anchor record was read");
    }

    /// **A deleted newer anchor falls back to the older one, and `Ok` says which** (#933's review, round 3). A member that
    /// tombstones the newest anchor and the events after the anchor before it leaves a shortened run that verifies
    /// against that older anchor — the audit chain's truncation is not detected — so `Ok` names the anchor that matched:
    /// its seq and its two events, not the three the caller sealed last.
    #[tokio::test]
    async fn a_deleted_newer_anchor_falls_back_and_ok_names_the_older_one() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "cut-run").unwrap();
        record_divergent_run(&rec);
        rec.anchor().expect("first anchor");
        let older = agent.audit_stream(&me).into_iter().rev().find(|r| r.record.target == "reason/cut-run").unwrap();
        let late = rec.record("tool_call", json!({"name": "later", "ok": true}));
        rec.anchor().expect("second anchor");
        let newer = agent.audit_stream(&me).into_iter().rev().find(|r| r.record.target == "reason/cut-run").unwrap();
        assert_eq!(verify_anchor(&agent, &me, "cut-run").map(|a| (a.seq, a.events)), Ok((newer.record.seq, 3)));
        assert!(agent.kv().delete(mycelium::audit_key(&me, newer.record.seq)));
        let late_key = agent.kv().scan_prefix("log/reason/cut-run/").into_iter().map(|(k, _)| k).find(|k| k.contains(&format!("/{late:016x}/"))).unwrap();
        assert!(agent.kv().delete(late_key));
        let verified = verify_anchor(&agent, &me, "cut-run");
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        let a = verified.expect("the shortened run verifies against the older anchor");
        assert_eq!((a.seq, a.hlc, a.events), (older.record.seq, older.record.hlc, 2), "Ok did not name the anchor that matched");
    }

    /// **A look-alike record sealed after the anchor does not hide it** (#933's review, L2). Another component can seal
    /// a record with the anchor's principal, target and action — a denial (`mycelium-guardrails`' `seal_denial`), or an
    /// application's record with another detail. The anchor is the latest record that is one. Seen failing with
    /// `verify_anchor` planted to take the latest record at the target, whatever it holds.
    #[tokio::test]
    async fn a_look_alike_record_after_the_anchor_does_not_hide_it() {
        let (agent, cert_dir) = tls_agent().await;
        let me = agent.node_id().clone();
        let rec = TraceRecorder::new(agent.clone(), "busy-run").unwrap();
        record_divergent_run(&rec);
        rec.anchor().expect("anchored");
        for (outcome, detail) in [
            (mycelium::AuditOutcome::Denied, Some(json!({"events": 9, "sha256": "00".repeat(32)}).to_string())),
            (mycelium::AuditOutcome::Success, Some("an application note".to_string())),
            (mycelium::AuditOutcome::Success, None),
        ] {
            agent.audit(mycelium::AuditAction::Invoke, ANCHOR_PRINCIPAL, "reason/busy-run", outcome, detail).unwrap();
        }
        let verified = verify_anchor(&agent, &me, "busy-run").map(|a| a.form);
        agent.shutdown_with_timeout(Duration::from_secs(5)).await;
        let _ = std::fs::remove_dir_all(&cert_dir);
        assert_eq!(verified, Ok(TraceDigestForm::Raw), "a look-alike record hid the anchor");
    }
}
