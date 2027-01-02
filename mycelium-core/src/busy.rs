//! **A node that is full says so.** A call that no receiver of its kind could take, since each one's queue was full, has not run, and the
//! node knows it at once. It tells the caller, which may then send the call again without running it twice; a timeout would leave it
//! unknown.
//!
//! - **Said only of a call that no receiver took** ([`SignalHandlers::deliver`](crate::signal::SignalHandlers::deliver)). A call that waits
//!   in a queue or has begun is never called busy. A later copy of a refused call is a duplicate to this process, and no other process runs
//!   it ([`process`](crate::process)).
//! - **The word names a frame, by the frame's own nonce**, and a call's frame carries its correlation nonce as that (`call_nonce`). A
//!   process takes one frame of a nonce, whoever sends it: either the call's own came first, and another under its nonce is a duplicate that is
//!   neither run nor refused, or the other was refused first, and then the call's own is the duplicate and never runs. So nobody, not a relay that knows
//!   the nonce either, can have this node say of a call that runs that it did not. The seen-set remembers a nonce for a minute at the least
//!   ([`AT_LEAST_MS`](crate::seen::AT_LEAST_MS)), and a caller believes the word for [`BELIEVED_FOR`] after it began.
//! - **Cheap, or a flood is made worse by its refusals.** The refused calls are gathered for `GATHER_MS` and told in one frame for each
//!   caller, signed once. At most `CALLERS_AT_ONCE` callers are told at a time, and `WAITING_MAX` calls wait to be told; what is past that is
//!   counted ([`Busy::untold`]) and ends as a timeout.
//! - **Signed under `[tls]`**, as `call/busy`, by the node that refuses: a caller that believes a made-up `busy` sends a call again that
//!   ran. One that does not verify is counted and changes nothing. In plaintext a member on the path can make one up, as it can make up any reply.

use crate::context::CoreCtx;
use crate::node_id::NodeId;
use crate::signal::{Signal, SignalScope};
use bytes::{BufMut, Bytes, BytesMut};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// "These calls of yours were not run: I am full." The payload is their number (`u32`), their correlation nonces, and under `[tls]` the
/// signature.
pub const CALL_BUSY: &str = "sys.call-busy.v1";

/// How long refused calls are gathered before their callers are told.
const GATHER_MS: u64 = 5;
/// How many callers are told at a time: with [`GATHER_MS`], what a flood of made-up callers can have signed.
const CALLERS_AT_ONCE: usize = 16;
/// How many refused calls wait to be told.
const WAITING_MAX: usize = 16_384;
/// The most calls one frame names.
const IN_ONE_FRAME: usize = 1_024;

/// How long after a call began its caller believes that it was not run: well within the minute for which a callee's seen-set holds a nonce at the
/// least. After it a made-up frame could be refused in the name of a call that runs.
pub const BELIEVED_FOR: std::time::Duration = std::time::Duration::from_secs(30);
const _: () = assert!(BELIEVED_FOR.as_millis() as u64 * 2 <= crate::seen::AT_LEAST_MS);

/// The caller's process: the node and its name.
type Caller = (NodeId, u64);

#[derive(Debug, Default)]
struct Waiting {
    calls:  HashMap<Caller, Vec<u64>>,
    /// Whose turn it is.
    turn:   VecDeque<Caller>,
    number: usize,
    /// A task tells them.
    told_by_a_task: bool,
}

/// The calls this node refused because it was full, and what it heard of its own.
#[derive(Debug, Default)]
pub struct Busy {
    waiting: Mutex<Waiting>,
    /// Calls refused here whose callers were told.
    pub told:    AtomicU64,
    /// Calls refused here whose callers were not: too many at a time, or no room to send.
    pub untold:  AtomicU64,
    /// Calls of this node's that a peer said it did not run.
    pub heard:   AtomicU64,
    /// Frames that said so and did not verify.
    pub refused: AtomicU64,
}

/// The correlation nonce of a signal that may be a call: one to a single node, of no kind that answers or that consensus sends. Whether
/// somebody waits for an answer only the sender knows; to one that does not, `busy` means nothing.
fn call_nonce(sig: &Signal) -> Option<u64> {
    use crate::signal::signal_kind::{BULK_RESULT, CALL_REFUSED, RPC_RESULT};
    if !matches!(sig.scope, SignalScope::Individual(_)) || crate::signal::never_shed(&sig.kind) || [RPC_RESULT, BULK_RESULT, CALL_REFUSED, CALL_BUSY].contains(&&*sig.kind) {
        return None;
    }
    correlation_nonce(&sig.payload)
}

/// The correlation nonce a call's payload begins with; its frame has the same.
pub(crate) fn correlation_nonce(payload: &[u8]) -> Option<u64> {
    payload.first_chunk::<8>().map(|b| u64::from_le_bytes(*b)).filter(|n| *n != 0)
}

/// `sig` was taken by no receiver, as all were full: its caller is told, if it is a call.
pub fn refuse(ctx: &Arc<CoreCtx>, sig: &Signal) {
    let Some(nonce) = call_nonce(sig) else { return };
    // Under another nonce it is no call: a one-way signal, or somebody else's words about a call that may run.
    if nonce != sig.nonce { return; }
    if sig.sender == ctx.node_id { return refuse_own(ctx, sig); }
    let caller = (sig.sender.clone(), sig.process);
    let start = {
        let mut w = ctx.busy.waiting.lock().unwrap_or_else(|e| e.into_inner());
        // No node of this version names no process: one that does not could not read the word, and made-up callers draw no signature.
        if w.number >= WAITING_MAX || sig.process == 0 {
            drop(w);
            ctx.busy.count(&ctx.busy.untold, "untold", 1);
            return;
        }
        w.number += 1;
        if let Some(calls) = w.calls.get_mut(&caller) { calls.push(nonce) } else {
            w.calls.insert(caller.clone(), vec![nonce]);
            w.turn.push_back(caller);
        }
        !std::mem::replace(&mut w.told_by_a_task, true)
    };
    if start {
        let ctx = Arc::clone(ctx);
        tokio::spawn(async move { tell(&ctx).await });
    }
}

/// [`refuse`] for a call this node sent to itself: the caller is here, and no frame is needed.
pub(crate) fn refuse_own(ctx: &CoreCtx, sig: &Signal) {
    let Some(nonce) = call_nonce(sig).filter(|n| *n == sig.nonce) else { return };
    if sig.sender == ctx.node_id && claim(ctx, &ctx.node_id, sig.process, nonce) { ctx.busy.count(&ctx.busy.told, "told", 1); }
}

/// Tells the callers that wait, a few at a time, until none does.
async fn tell(ctx: &CoreCtx) {
    loop {
        crate::sim_seam::sleep_ms("call/busy", GATHER_MS).await;
        let now: Vec<(Caller, Vec<u64>)> = {
            let mut w = ctx.busy.waiting.lock().unwrap_or_else(|e| e.into_inner());
            let n = w.turn.len().min(CALLERS_AT_ONCE);
            let callers: Vec<Caller> = w.turn.drain(..n).collect();
            let now: Vec<_> = callers.into_iter().filter_map(|c| w.calls.remove(&c).map(|calls| (c, calls))).collect();
            w.number -= now.iter().map(|(_, calls)| calls.len()).sum::<usize>();
            if now.is_empty() {
                w.told_by_a_task = false;
                return;
            }
            now
        };
        for ((node, process), calls) in now {
            for some in calls.chunks(IN_ONE_FRAME) {
                let sent = crate::ops::emit_answer(ctx, Arc::from(CALL_BUSY), node.clone(), process, frame(ctx, &node, process, some));
                let (counter, what) = if sent { (&ctx.busy.told, "told") } else { (&ctx.busy.untold, "untold") };
                ctx.busy.count(counter, what, some.len() as u64);
            }
        }
    }
}

impl Busy {
    fn count(&self, counter: &AtomicU64, _what: &'static str, n: u64) {
        counter.fetch_add(n, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("gossip_busy_calls_total", "what" => _what).increment(n);
    }
}

/// The word to `_caller` that `calls` were not run.
pub fn frame(ctx: &CoreCtx, _caller: &NodeId, _process: u64, calls: &[u64]) -> Bytes {
    let mut b = BytesMut::with_capacity(4 + calls.len() * 8 + 128);
    b.put_u32_le(calls.len() as u32);
    for nonce in calls { b.put_u64_le(*nonce); }
    #[cfg(feature = "tls")]
    if let Some(tls) = ctx.tls.get() {
        let said = signed_payload(ctx.node_id.as_str(), ctx.names.mine(), _caller.as_str(), _process, calls);
        if let Ok(s) = crate::sig::sign(&crate::sig::domain::CALL_BUSY, tls.fleet(), &crate::sig::SecretKey::ed25519(&tls.signing_key()), &said) {
            b.extend_from_slice(s.to_base64().as_bytes());
        }
    }
    let _ = ctx;
    b.freeze()
}

/// The calls a frame names, and its signature.
fn parse(payload: &[u8]) -> Option<(Vec<u64>, &[u8])> {
    let n = u32::from_le_bytes(*payload.first_chunk::<4>()?) as usize;
    if n == 0 || n > IN_ONE_FRAME { return None; }
    let calls = payload.get(4..4 + n * 8)?;
    Some((calls.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().expect("8 bytes"))).collect(), &payload[4 + n * 8..]))
}

/// **What a node signs when it is full**, as `call/busy` in its fleet: itself and its process, the caller and its process, and the calls it
/// did not run. A string is its `u32` length and its bytes; integers are little-endian.
#[cfg(feature = "tls")]
fn signed_payload(callee: &str, process: u64, caller: &str, caller_process: u64, calls: &[u64]) -> Vec<u8> {
    let mut b = Vec::new();
    for (node, process) in [(callee, process), (caller, caller_process)] {
        b.extend_from_slice(&(node.len() as u32).to_le_bytes());
        b.extend_from_slice(node.as_bytes());
        b.extend_from_slice(&process.to_le_bytes());
    }
    b.extend_from_slice(&(calls.len() as u32).to_le_bytes());
    for nonce in calls { b.extend_from_slice(&nonce.to_le_bytes()); }
    b
}

/// `callee`'s process `process` says that it did not run some calls of this node's: whoever waits for one is told.
pub(crate) fn heard(ctx: &CoreCtx, callee: &NodeId, process: u64, payload: &[u8]) {
    let holds = parse(payload).filter(|(calls, signature)| holds(ctx, callee, process, calls, signature));
    let Some((calls, _)) = holds else {
        let n = ctx.busy.refused.fetch_add(1, Ordering::Relaxed);
        if n.is_multiple_of(256) { tracing::warn!(%callee, refused = n + 1, "a word that calls were not run, which that node did not sign: ignored"); }
        return;
    };
    for nonce in calls {
        if claim(ctx, callee, process, nonce) { ctx.busy.heard.fetch_add(1, Ordering::Relaxed); }
    }
}

fn holds(ctx: &CoreCtx, _callee: &NodeId, _process: u64, _calls: &[u64], _signature: &[u8]) -> bool {
    #[cfg(feature = "tls")]
    if let Some(tls) = ctx.tls.get() {
        let said = signed_payload(_callee.as_str(), _process, ctx.node_id.as_str(), ctx.names.mine(), _calls);
        return std::str::from_utf8(_signature).ok().and_then(|s| crate::sig::Signature::from_base64(s).ok())
            .is_some_and(|s| crate::sig::verify(&crate::sig::domain::CALL_BUSY, tls.fleet(), &ctx.trusted_public_keys(_callee), &said, &s).is_ok());
    }
    let _ = ctx;
    true
}

/// Tells the call of this node's that waits under `nonce` for `callee`, if one does.
fn claim(ctx: &CoreCtx, callee: &NodeId, process: u64, nonce: u64) -> bool {
    ctx.reply_interceptor.as_ref().is_some_and(|claim| claim(&Signal {
        kind: Arc::from(CALL_BUSY), scope: SignalScope::Individual(ctx.node_id.clone()), payload: Bytes::copy_from_slice(&nonce.to_le_bytes()),
        sender: callee.clone(), nonce, process, named: ctx.names.mine(),
        // Its signature was checked above.
        straight: true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_read_back_and_nothing_else_is() {
        let whole = [&2u32.to_le_bytes()[..], &7u64.to_le_bytes(), &9u64.to_le_bytes(), b"c2ln"].concat();
        assert_eq!(parse(&whole), Some((vec![7, 9], &b"c2ln"[..])));
        for bad in [&b""[..], &[1, 0, 0], &0u32.to_le_bytes(), &whole[..19], &(IN_ONE_FRAME as u32 + 1).to_le_bytes(), &u32::MAX.to_le_bytes()] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    /// Only a signal that may be a call has a caller to tell.
    #[test]
    fn busy_is_said_of_a_call_alone() {
        let me = NodeId::new("127.0.0.1", 1).unwrap();
        let sig = |kind: &str, scope, payload: &'static [u8]| Signal { kind: Arc::from(kind), scope, payload: Bytes::from_static(payload), sender: me.clone(), nonce: 1, process: 1, named: 1, straight: true };
        let one = || SignalScope::Individual(me.clone());
        assert_eq!(call_nonce(&sig("k", one(), b"\x05\0\0\0\0\0\0\0x")), Some(5));
        for not in [sig("k", SignalScope::Cluster, b"12345678"), sig("k", one(), b"1234567"), sig("rpc.result", one(), b"12345678"), sig("consensus.vote", one(), b"12345678"), sig(CALL_BUSY, one(), b"12345678")] {
            assert_eq!(call_nonce(&not), None, "{}", not.kind);
        }
    }

    /// **What the word signs is what the vectors state**, made without this code.
    #[cfg(feature = "tls")]
    #[test]
    fn a_busy_words_payload_is_the_vectors() {
        let file: serde_json::Value = serde_json::from_str(include_str!("../../tests/fixtures/sig-v3/call__busy.json")).unwrap();
        for v in file["vectors"].as_array().unwrap() {
            let (s, n) = (|k: &str| v["states"][k].as_str().unwrap(), |k: &str| v["states"][k].as_u64().unwrap());
            let calls: Vec<u64> = v["states"]["calls"].as_array().unwrap().iter().map(|c| c.as_u64().unwrap()).collect();
            let ours: String = signed_payload(s("callee"), n("process"), s("caller"), n("caller_process"), &calls).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(ours, v["payload_hex"].as_str().unwrap());
        }
    }
}
