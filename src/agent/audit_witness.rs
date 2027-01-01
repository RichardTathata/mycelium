//! **Notes on what a node saw of another's audit stream** (`docs/operations/audit.md`). A signature has no time in it, so a record
//! signed with a key that was stolen since is worth no more than somebody's word that it was there before. A node remembers what it saw
//! ([`audit_history`](super::audit_history)); a note is that memory said aloud: an ordinary audit record in the witness's own stream, signed
//! like any other, that says **what it saw and nothing more**: a stream, a seq, a hash, and when.
//!
//! **Who.** Nobody appoints witnesses. For each stream every member has a rank, from a hash of both names. The first three note it once in
//! an interval (`audit_witness_secs`). The next ones step in a quarter of an interval later each, where fewer than three have, so a member that
//! is down, or that keeps no audit log, is replaced by nobody's decision. In a fleet of three there are two witnesses, in one of two there is
//! one, and a node alone has none.
//!
//! **A note is not news.** A stream that grew by notes alone is not noted again, or idle nodes would write for ever.
//!
//! **After its own rotation** a witness says again, under its new key, what it had said under the old one, with the times it had given: a
//! reader outside the fleet believes a witness under the newest key it is shown. And after it pruned its own log, whose old notes went with the
//! rest: at most sixteen a stream, further apart the older they are.
//!
//! **The time in a note is the fleet's**, by the witness's hybrid clock, which every message it takes in pushes on. By its own clock alone a
//! witness whose clock is behind would vouch for what was written after a theft.
//!
//! **What lying witnesses can do.** A member can choose its name, and so its rank. Without the node's key a witness can say nothing of a record that the
//! node did not sign, so three of one hand can withhold their notes, or say they saw something else. **With a key stolen from the node, one lying
//! witness is enough to make a forged record read `witnessed`.** That is why the answer has the number of the witnesses, and their names.

use super::audit::{AuditAction, AuditOutcome, AuditRecord};
use super::audit_history::{Chain, Judged, Point};
use super::TaskCtx;
use crate::node_id::NodeId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The target of a note, an [`AuditAction::Admin`] record of the principal `mycelium`.
pub const WITNESS_TARGET: &str = "audit/witness";
/// How many members note each stream.
pub const WITNESSES: usize = 3;
/// The request a node makes for a note now.
pub(crate) const RPC_KIND: &str = "sys.audit-note.v1";
/// The most entries of one note.
const MAX_SAW: usize = 64;
/// How often one stream's owner is given a new note on request.
const ASKED_EVERY_MS: u64 = 60_000;
/// How long a witness waits for a record it was asked about to reach it, and the asker for the witness.
const ARRIVES_MS: u64 = 5_000;
/// How far down the rank a witness still answers a request: the first three, with room for those that are away.
const ASKABLE: usize = 16;
const ANSWERS: std::time::Duration = std::time::Duration::from_secs(8);

/// One thing a witness saw.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Saw {
    node: String,
    seq: u64,
    content_hash: String,
    at_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct Note {
    saw: Vec<Saw>,
}

/// **What a witness said it saw** of a stream, from a note that stands in the witness's own stream.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WitnessNote {
    pub witness: NodeId,
    /// The seq and content hash of the record it saw, with everything that one links to.
    pub seq: u64,
    pub content_hash: [u8; 32],
    /// When it saw it, Unix ms, by the witness's clock.
    pub at_ms: u64,
    /// The seq of the note in the witness's stream.
    pub note_seq: u64,
    /// The key the note is signed with.
    pub key: [u8; 32],
}

/// The notes on each stream.
pub(crate) type Notes = HashMap<NodeId, Vec<WitnessNote>>;

fn hex32(b: &[u8; 32]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex32(s: &str) -> Option<[u8; 32]> {
    let b: Option<Vec<u8>> = (s.len() == 64 && s.is_ascii()).then(|| (0..32).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect())?;
    b?.try_into().ok()
}

pub(crate) fn is_note(r: &AuditRecord) -> bool {
    r.target == WITNESS_TARGET && r.action == AuditAction::Admin && r.principal == "mycelium"
}

/// What `r`, signed with `key`, says of others' streams. Nothing of its own node's, and nothing dated after the note itself.
pub(crate) fn read(r: &AuditRecord, key: [u8; 32]) -> Vec<(NodeId, WitnessNote)> {
    if !is_note(r) {
        return Vec::new();
    }
    let latest = mycelium_core::hlc::physical_ms(r.hlc).saturating_add(super::audit_history::THEFT_MARGIN_MS);
    let note: Option<Note> = r.detail.as_deref().and_then(|d| serde_json::from_str(d).ok());
    note.into_iter()
        .flat_map(|n| n.saw)
        .filter(|s| s.at_ms <= latest)
        .filter_map(|s| Some((s.node.parse::<NodeId>().ok()?, unhex32(&s.content_hash)?, s)))
        .filter(|(node, ..)| *node != r.node_id)
        .map(|(node, content_hash, s)| (node, WitnessNote { witness: r.node_id.clone(), seq: s.seq, content_hash, at_ms: s.at_ms, note_seq: r.seq, key }))
        .collect()
}

/// The time by the fleet's clock as this node has it: never behind what it has heard.
pub(crate) fn fleet_now(ctx: &TaskCtx) -> u64 {
    mycelium_core::hlc::physical_ms(ctx.hlc.tick())
}

/// The members a stream's notes may come from, the first to note it first.
fn ranked(ctx: &TaskCtx, stream: &NodeId) -> Vec<NodeId> {
    let mut members: Vec<NodeId> = ctx.peers.pin().keys().cloned().chain([ctx.node_id.clone()]).filter(|m| m != stream).collect();
    members.sort_by_cached_key(|m| mycelium_core::tls::sha256(format!("{WITNESS_TARGET}|{stream}|{m}").as_bytes()));
    members.dedup();
    members
}

/// What of a stream its witnesses have not noted, by the notes known: the newest record that stands, and the date (HLC) of the first above what they have.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Unnoted {
    tip: (u64, [u8; 32]),
    since: u64,
}

/// A stream that is owed a note.
pub(crate) struct Owed {
    node: NodeId,
    tip: (u64, [u8; 32]),
    age_ms: u64,
    rank: usize,
}

/// Whether `node`'s stream, as `judged`, has something its witnesses have not noted, going by the notes known.
pub(crate) fn unnoted(ctx: &TaskCtx, node: &NodeId, judged: &Judged, notes: &[WitnessNote]) -> Option<Unnoted> {
    if node == &ctx.node_id {
        return None;
    }
    let tip = judged.newest_under_current()?;
    // How far each witness has seen this very history.
    let mut seen: HashMap<&NodeId, u64> = HashMap::new();
    for n in notes.iter().filter(|n| judged.has(n.seq, &n.content_hash)) {
        let upto = seen.entry(&n.witness).or_default();
        *upto = (*upto).max(n.seq);
    }
    let mine = seen.get(&ctx.node_id).copied();
    let mut upto: Vec<u64> = seen.into_values().collect();
    upto.sort_unstable_by(|a, b| b.cmp(a));
    let enough = upto.get(WITNESSES - 1).copied();
    let covered = mine.max(enough);
    // The first record above that which is not a note itself.
    let first = judged.records.iter().map(|r| &r.signed.record).filter(|r| covered.is_none_or(|c| r.seq > c) && r.seq <= tip.0).find(|r| !is_note(r))?;
    Some(Unnoted { tip, since: first.hlc })
}

pub(crate) fn owed(ctx: &TaskCtx, node: &NodeId, of: Unnoted, now: u64) -> Option<Owed> {
    let age_ms = now.saturating_sub(mycelium_core::hlc::physical_ms(of.since));
    let rank = ranked(ctx, node).iter().position(|m| *m == ctx.node_id)?;
    Some(Owed { node: node.clone(), tip: of.tip, age_ms, rank })
}

/// Of what is owed, what this node notes now: all it is a first witness of, once one is due, so that they go in one record; and what
/// others should have noted and have not.
fn due(owed: Vec<Owed>, every_ms: u64) -> Vec<Owed> {
    let ripe = |o: &Owed| o.age_ms >= every_ms.saturating_add((o.rank / WITNESSES) as u64 * (every_ms / 4));
    if !owed.iter().any(ripe) {
        return Vec::new();
    }
    owed.into_iter().filter(|o| ripe(o) || (o.rank < WITNESSES && o.age_ms >= every_ms / 2)).collect()
}

/// Write `saw` down, and what was written.
fn seal(ctx: &TaskCtx, saw: Vec<Saw>) -> Vec<Saw> {
    let mut written = Vec::new();
    for part in saw.chunks(MAX_SAW) {
        let Ok(detail) = serde_json::to_string(&Note { saw: part.to_vec() }) else { continue };
        if let Err(e) = super::audit::seal_and_write(ctx, AuditAction::Admin, "mycelium", WITNESS_TARGET, AuditOutcome::Success, Some(detail)) {
            tracing::warn!(node = %ctx.node_id, error = %e, "audit: a note on other nodes' streams was not sealed; it is tried again at the next look");
        } else {
            written.extend_from_slice(part);
        }
    }
    written
}

impl Saw {
    /// As a note of this node's, for the notes it goes by until it reads it back.
    fn own(&self, ctx: &TaskCtx, key: [u8; 32]) -> Option<(NodeId, WitnessNote)> {
        let note = WitnessNote { witness: ctx.node_id.clone(), seq: self.seq, content_hash: unhex32(&self.content_hash)?, at_ms: self.at_ms, note_seq: u64::MAX, key };
        Some((self.node.parse().ok()?, note))
    }
}

/// Note what is due, and say again what this node had noted and its log no longer holds under its current key: after a rotation, and after it
/// pruned. `before` are the notes of the look before, `lowest` the first seq held of each stream. What it wrote goes into `notes` at once, or the next
/// look would write it again.
pub(crate) fn round(ctx: &TaskCtx, owed: Vec<Owed>, before: &Notes, notes: &mut Notes, lowest: &HashMap<NodeId, u64>, now: u64) {
    let every_ms = ctx.config.audit_witness_secs.saturating_mul(1_000);
    let Some(tls) = ctx.tls.get().filter(|_| every_ms > 0) else { return };
    // A node that is fetching its own log does not know yet what it had noted.
    if ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).waiting.is_some() {
        return;
    }
    let current = tls.verifying_key_bytes();
    let lowest_own = lowest.get(&ctx.node_id).copied();
    let mut saw: Vec<Saw> = Vec::new();
    let mut again: HashSet<super::audit_history::Noted> = HashSet::new();
    for (node, lowest) in lowest {
        let mine = |of: &Notes| of.get(node).into_iter().flatten().filter(|n| n.witness == ctx.node_id && n.seq >= *lowest).cloned().collect::<Vec<_>>();
        let held = mine(notes);
        let mut said = [mine(before), held.clone()].concat();
        said.sort_by_key(|n| (n.at_ms, n.seq));
        said.dedup_by_key(|n| (n.seq, n.content_hash));
        let mut kept = Chain::default();
        said.iter().for_each(|n| kept.push(Point::new(n.seq, n.content_hash, n.key, n.at_ms)));
        let gone = kept.points.iter().filter(|p| !held.iter().any(|n| n.key == current && (n.seq, n.content_hash) == (p.seq, p.hash)));
        let gone: Vec<&Point> = gone.filter(|p| ctx.audit_history.to_say_again((current, lowest_own), &(node.clone(), p.seq, p.hash))).collect();
        again.extend(gone.iter().map(|p| (node.clone(), p.seq, p.hash)));
        saw.extend(gone.into_iter().map(|p| Saw { node: node.to_string(), seq: p.seq, content_hash: hex32(&p.hash), at_ms: p.at_ms }));
    }
    saw.sort_by(|a, b| (&a.node, a.seq).cmp(&(&b.node, b.seq)));
    saw.extend(due(owed, every_ms).into_iter().map(|o| Saw { node: o.node.to_string(), seq: o.tip.0, content_hash: hex32(&o.tip.1), at_ms: now }));
    let written = seal(ctx, saw);
    for (node, note) in written.iter().filter_map(|s| s.own(ctx, current)) {
        // Marked once it is sealed: one that the log did not take is tried again at the next look.
        if let Some(said) = again.take(&(node.clone(), note.seq, note.content_hash)) {
            ctx.audit_history.has_said_again(said);
        }
        notes.entry(node).or_default().push(note);
    }
}

// ── A note now ──────────────────────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize)]
struct Ask {
    seq: u64,
    content_hash: String,
}

#[derive(Serialize, Deserialize)]
enum Answer {
    Saw(Saw),
    No(String),
}

/// What one member answered to a request for a note now: the seq it noted the stream up to and when (Unix ms), or why it did not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskedNote {
    pub witness: NodeId,
    pub answer: Result<(u64, u64), String>,
}

/// **Ask for notes on this node's stream now**, before planned work: of its first three witnesses, and of the next where one does not
/// answer. What each says, or why not; the seq asked for.
pub(crate) async fn ask_now(ctx: &Arc<TaskCtx>) -> Result<(u64, Vec<AskedNote>), String> {
    let head = {
        let chain = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
        if chain.waiting.is_some() {
            return Err("this node has just started and is fetching its audit log; ask again".into());
        }
        chain.next_seq.checked_sub(1).map(|seq| (seq, chain.last_hash))
    };
    let (seq, hash) = head.ok_or("this node has sealed no audit record yet")?;
    let ask = serde_json::to_vec(&Ask { seq, content_hash: hex32(&hash) }).map_err(|e| e.to_string())?;
    let mut said = Vec::new();
    let mut waiting = ranked(ctx, &ctx.node_id).into_iter();
    let mut asked = tokio::task::JoinSet::new();
    let mut wanted = WITNESSES;
    loop {
        while asked.len() < wanted
            && let Some(node) = waiting.next()
        {
            let (ctx, ask) = (Arc::clone(ctx), ask.clone());
            asked.spawn(async move {
                let answer = super::rpc::rpc_call_ctx(&ctx, node.clone(), RPC_KIND.into(), ask.into(), ANSWERS).await;
                let said = match answer.map(|b| serde_json::from_slice::<Answer>(&b)) {
                    Ok(Ok(Answer::Saw(s))) => Ok((s.seq, s.at_ms)),
                    Ok(Ok(Answer::No(why))) => Err(why),
                    Ok(Err(_)) => Err("it gave no answer that can be read".to_string()),
                    Err(_) => Err("it did not answer: it is down, or keeps no audit log".to_string()),
                };
                AskedNote { witness: node, answer: said }
            });
        }
        match asked.join_next().await {
            Some(Ok(one)) => {
                wanted -= usize::from(one.answer.is_ok());
                said.push(one);
            }
            Some(Err(e)) => return Err(e.to_string()),
            None => return Ok((seq, said)),
        }
    }
}

/// Answer other nodes' requests for a note on their own streams.
pub(crate) fn serve(agent: &crate::GossipAgent) {
    let mut rx = agent.service().rpc_rx(RPC_KIND);
    let ctx = Arc::clone(&agent.service().ctx);
    tokio::spawn(async move {
        while let Some(request) = rx.recv().await {
            let ctx = Arc::clone(&ctx);
            // One at a time a stream; other streams' owners do not wait for it.
            tokio::spawn(async move {
                let answer = match serde_json::from_slice::<Ask>(&request.payload()) {
                    Ok(ask) => note_now(&ctx, request.sender(), &ask).await,
                    Err(_) => Answer::No("the request cannot be read".into()),
                };
                super::rpc::rpc_respond_ctx(&ctx, &request, serde_json::to_vec(&answer).unwrap_or_default());
            });
        }
    });
}

fn no(why: &str) -> Answer {
    Answer::No(why.into())
}

async fn note_now(ctx: &Arc<TaskCtx>, owner: &NodeId, ask: &Ask) -> Answer {
    if ctx.config.audit_witness_secs == 0 {
        return no("it writes no notes (audit_witness_secs = 0)");
    }
    let Some(hash) = unhex32(&ask.content_hash) else { return no("the request cannot be read") };
    if owner == &ctx.node_id {
        return no("a node does not note its own stream");
    }
    let deadline = mycelium_core::sim_seam::mono_now_ns().saturating_add(ARRIVES_MS * 1_000_000);
    while ctx.kv_state.store.pin().get(super::audit::audit_key(owner, ask.seq).as_str()).is_none() {
        if mycelium_core::sim_seam::mono_now_ns() >= deadline {
            return no("the records have not reached it");
        }
        mycelium_core::sim_seam::sleep_ms("audit.note.arrives", 50).await;
    }
    if ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).waiting.is_some() {
        return no("it has just started and is fetching its own log; ask again");
    }
    // A member could ask every node there is, and each note is at every node for good.
    if ranked(ctx, owner).iter().position(|m| *m == ctx.node_id).is_none_or(|rank| rank >= ASKABLE) {
        return no("it is not among the first witnesses of this stream");
    }
    let (at, owner, wanted) = (Arc::clone(ctx), owner.clone(), ask.seq);
    let looked = tokio::task::spawn_blocking(move || {
        if !super::audit::judged_stream(&at, &at.node_id).stands_now() {
            return no("its own audit log does not stand, so its note would count for nothing");
        }
        let judged = super::audit::judged_stream(&at, &owner);
        let now = fleet_now(&at);
        if !judged.has(wanted, &hash) {
            return no("the record asked about does not stand there");
        }
        let Some((seq, content_hash)) = judged.newest_under_current() else { return no("nothing in the stream is under a current key there") };
        // What it said a moment ago it does not write again.
        if let Some((upto, at_ms)) = at.audit_history.noted_lately(&owner, now, ASKED_EVERY_MS) {
            return if upto >= wanted { Answer::Saw(Saw { node: owner.to_string(), seq: upto, content_hash: String::new(), at_ms }) } else { no("it wrote a note on this stream less than a minute ago; ask again") };
        }
        let saw = Saw { node: owner.to_string(), seq, content_hash: hex32(&content_hash), at_ms: now };
        let Ok(detail) = serde_json::to_string(&Note { saw: vec![saw.clone()] }) else { return no("the note cannot be written") };
        match super::audit::seal_and_write(&at, AuditAction::Admin, "mycelium", WITNESS_TARGET, AuditOutcome::Success, Some(detail)) {
            Ok(super::audit_start::AuditSealed::Sealed(_)) => {}
            _ => return no("its own audit log did not take the note"),
        }
        at.audit_history.noted_on_request(owner, seq, now);
        if let Some((node, note)) = at.tls.get().and_then(|t| saw.own(&at, t.verifying_key_bytes())) {
            at.audit_history.take_in(node, note);
        }
        Answer::Saw(saw)
    })
    .await;
    looked.unwrap_or_else(|_| no("it could not look at the stream"))
}

#[cfg(test)]
#[path = "audit_witness_tests.rs"]
pub(crate) mod tests;
