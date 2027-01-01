//! **Strict eligibility, from a history source that establishes its own coverage** — realignment
//! repairs A3 (`docs/plans/realignment-repairs.md` §3.4, D4).
//!
//! ```text
//! cargo run --example strict_eligibility --features tls
//! ```
//!
//! # The setting
//!
//! A food co-op rotates its coordinator role every four weeks, and its members agreed that nobody
//! holds it for more than **two terms in a row**, nor for more than **three terms in all** — so the
//! work of running the pick-ups and the supplier rota keeps being learned by new people. The members' assembly is the appointing
//! authority: it records each appointment in the knowledge layer and publishes a **signed head** on
//! one stream, `appointments/coordinator`, each head naming the head before it.
//!
//! # The claim this exists to make checkable
//!
//! *Unknown history is never eligible* — and the history's coverage is established by the **source**,
//! never asserted by the caller. `mandate::history_source::history_from_appointment_stream` walks back
//! from **this node's reader's checkpoint** along the heads' `prev` digests, authenticating each against
//! the assembly's keys as this node holds them; a linked head whose appointment record this node cannot
//! fetch is a gap, and only what follows the last gap is vouched for. `eligibility::eligible_strict`
//! then answers per configured rule: `Eligible`, `Ineligible`, or `Unknown` naming what is missing.
//!
//! Six asserted acts and a closing note — the program exits non-zero on a miss:
//!
//! 1. the assembly publishes six appointments; a member's node verifies them and its reader advances;
//! 2. a candidate who rested for two terms is **eligible**;
//! 3. a candidate who has served two terms in a row is **not eligible**;
//! 4. **unknown**: a node missing one appointment record (the lenient check says yes on the same
//!    records; cumulative tenure is unknown even for a candidate whose consecutive-terms rule stays
//!    decided), and a node whose reader holds no checkpoint for the stream (all heads presented to it);
//! 5. revoking the assembly's old signing key does **not** end the role's history — for a reader whose
//!    checkpoint is under the current key; one whose checkpoint is under the revoked key vouches for
//!    nothing. The revocation is a hand-built key view, not one learned through the identity path;
//! 6. readiness: the incoming coordinator has read the handover journal **and** is eligible.
//!
//! # What it does not demonstrate
//!
//! That the assembly published every appointment there was — a source vouches for the chain it holds.
//! That this node's reader has heard the assembly's newest head: "current" means as of the reader's
//! checkpoint. That a revocation reaches a node through the identity path — the key view here is built by
//! hand (`MemberKeys::revoked`), not read from `GossipAgent::knowledge_member_keys` under `compliance`. The
//! cooling-off rule: it does not fit this co-op's rules (a rest after every term would forbid the two-in-a-row
//! the members allow), so it is shown in `src/mandate/eligibility.rs`'s tests. Records and heads are handed over in-process here rather than gossiped; the gossip path is
//! the knowledge layer's own (`examples/knowledge_layer.rs`).

use ed25519_dalek::SigningKey;
use mycelium::knowledge::heads::{HeadCheckpoints, HeadVerdict, MemoryCheckpointStore, SignedHead};
use mycelium::knowledge::issuer::{MemberKeys, TrustedExternalIssuers};
use mycelium::knowledge::store::{Head, KnowledgeStore, SignedRecord};
use mycelium::knowledge::{IssuerId, KnowledgeRecord, RecordId, RecordKind};
use mycelium::mandate::eligibility::{eligible_strict, ready, NotReadyStrict, RuleVerdict, StrictEligibility, TermHistory};
use mycelium::mandate::handover::{eligible, EntryKind, HandoverJournal, IncumbencyRules, Ineligible, JournalEntry, Successor, TermRecord};
use mycelium::mandate::history_source::{history_from_appointment_stream, AppointmentStream, StreamOrigin};
use mycelium::mandate::{PrincipalId, TermId};
use mycelium::sig::{FleetId, SecretKey};
use mycelium::NodeId;
use std::collections::{HashMap, HashSet};

const DAY: u64 = 86_400_000;
const TERM: u64 = 28 * DAY;
const STREAM: &str = "appointments/coordinator";
const SUBJECT: &str = "riverside-food-coop/role/coordinator";

type Reader = HeadCheckpoints<MemoryCheckpointStore>;

fn step(n: u8, title: &str) {
    println!("\n\x1b[1m{n}. {title}\x1b[0m");
}

fn note(s: impl AsRef<str>) {
    println!("   {}", s.as_ref());
}

fn pid(s: &str) -> PrincipalId {
    PrincipalId::new(s).expect("a principal")
}

fn tid(n: u64) -> TermId {
    TermId::new(format!("term-{n}")).expect("a term id")
}

/// The co-op's fleet. A node has its own from its CA certificate (`GossipAgent::fleet_id`); no node runs here.
const FLEET: FleetId = match FleetId::from_bytes([1; 32]) {
    Some(fleet) => fleet,
    None => panic!("not zero"),
};

/// Who held term `n` (terms 1..=6).
fn holder(n: u64) -> &'static str {
    match n {
        1 => "amara",
        2 | 3 => "bea",
        4 => "chidi",
        _ => "dana", // 5 and 6
    }
}

/// The members' assembly: its node identity, the key it signed with before its annual meeting rotated
/// it, and the key it signs with since.
struct Assembly {
    node: NodeId,
    issuer: IssuerId,
    first_key: SigningKey,
    second_key: SigningKey,
}

/// What the assembly published: each appointment as a signed record, and the signed head on the stream
/// that points at it.
struct Published {
    records: Vec<SignedRecord>,
    heads: Vec<SignedHead>,
}

impl Assembly {
    fn new() -> Self {
        let node = NodeId::new("10.20.0.1", 7311).expect("a node id");
        Self {
            issuer: IssuerId::for_node(&node),
            node,
            first_key: SigningKey::from_bytes(&[11u8; 32]),
            second_key: SigningKey::from_bytes(&[13u8; 32]),
        }
    }

    /// The assembly's keys as a member's node holds them: both retained, and `revoked` revoked.
    fn key_view(&self, revoked: &[&SigningKey]) -> HashMap<NodeId, MemberKeys> {
        let keys = MemberKeys {
            retained: vec![self.first_key.verifying_key().to_bytes(), self.second_key.verifying_key().to_bytes()],
            revoked: revoked.iter().map(|k| k.verifying_key().to_bytes()).collect::<HashSet<_>>(),
            retired: HashMap::new(), // no node here has said when it replaced a key
        };
        HashMap::from([(self.node.clone(), keys)])
    }

    /// Terms 1..=6, four weeks each. Terms 1–3 were signed under the first key, 4–6 under the second;
    /// each head chains from the assembly's own previous head.
    fn publish(&self) -> Published {
        let mut records = Vec::new();
        let mut heads: Vec<SignedHead> = Vec::new();
        for n in 1..=6u64 {
            let sk = if n <= 3 { &self.first_key } else { &self.second_key };
            let term = TermRecord { holder: pid(holder(n)), term: tid(n), started_ms: n * TERM, ended_ms: (n + 1) * TERM };
            let body = serde_json::to_vec(&term).expect("a term record serialises");
            let record = KnowledgeRecord::new(self.issuer.clone(), RecordKind::Claim, n * TERM, SUBJECT, body, vec![])
                .expect("a well-formed appointment");
            let head = Head {
                issuer: self.issuer.clone(),
                stream: STREAM.into(),
                record: record.id().clone(),
                seq: n,
                prev: heads.last().map(|h| h.head.digest()),
            };
            // As the assembly's node signs its own: `GossipAgent::sign_knowledge_head`, `sign_knowledge_record`.
            let key = SecretKey::ed25519(sk);
            heads.push(SignedHead::sign(head, &key, Some(FLEET)).expect("signs"));
            records.push(SignedRecord::sign(record, &key, Some(FLEET)).expect("signs"));
        }
        Published { records, heads }
    }
}

/// A member's node: a knowledge store of verified records, and a reader holding checkpoints on streams.
struct MemberNode {
    store: KnowledgeStore,
    reader: Reader,
}

impl MemberNode {
    fn new() -> Self {
        Self { store: KnowledgeStore::new(), reader: HeadCheckpoints::open(MemoryCheckpointStore::new()).expect("a reader") }
    }

    /// Verify and keep each record (attributed to the assembly under a key this node holds).
    fn receive_records<'a>(&mut self, a: &Assembly, records: impl IntoIterator<Item = &'a SignedRecord>) {
        let keys = a.key_view(&[]);
        for r in records {
            let at = self.store.put_signed(r.clone(), Some(FLEET), &keys, &TrustedExternalIssuers::new());
            assert!(at.is_ok(), "the assembly's record verifies: {at:?}");
        }
    }

    /// Offer heads in order, as gossip would deliver them; each must advance the checkpoint.
    fn receive_heads(&mut self, a: &Assembly, heads: &[SignedHead]) {
        let keys = a.key_view(&[]);
        for h in heads {
            let v = self.reader.offer(h, heads, Some(FLEET), &keys, &TrustedExternalIssuers::new());
            assert!(matches!(v, HeadVerdict::Advanced { .. }), "the reader advances: {v:?}");
        }
    }

    /// An appointment as this node can fetch it: the assembly's record on the coordinator role, decoded.
    /// `None` for anything else — a record that is not an appointment is a gap, never a term.
    fn appointment(&self, id: &RecordId) -> Option<TermRecord> {
        let r = self.store.get(id)?;
        if r.subject() != SUBJECT || r.kind() != RecordKind::Claim {
            return None;
        }
        serde_json::from_slice(r.body()).ok()
    }

    /// The history this node's reader supports, given whatever heads are presented to it.
    fn history(&self, a: &Assembly, presented: &[SignedHead], keys: &HashMap<NodeId, MemberKeys>) -> TermHistory {
        let stream = AppointmentStream::from_reader(&self.reader, &a.issuer, STREAM);
        history_from_appointment_stream(
            &stream,
            presented,
            |id| self.appointment(id),
            Some(FLEET),
            keys,
            &TrustedExternalIssuers::new(),
            StreamOrigin::Unknown,
        )
    }
}

fn show(name: &str, e: &StrictEligibility) {
    note(format!("{name}: consecutive terms → {:?}", e.consecutive.as_ref().expect("configured")));
    note(format!("{:width$}  cumulative tenure → {:?}", "", e.cumulative.as_ref().expect("configured"), width = name.len()));
}

fn main() {
    println!("\x1b[1mStrict eligibility — a food co-op's rotating coordinator\x1b[0m");
    // ANCHOR: rules
    let mut rules = IncumbencyRules::default();
    rules.max_consecutive_terms = Some(2);
    rules.max_cumulative_ms = Some(3 * TERM);
    // ANCHOR_END: rules
    let now = 7 * TERM; // the start of term 7: who may coordinate it?
    note("the members' rules: nobody coordinates for more than two terms in a row, or three in all");
    note("terms 1–6: amara · bea · bea · chidi · dana · dana — term 7 is being filled");

    let assembly = Assembly::new();
    let published = assembly.publish();
    let keys = assembly.key_view(&[]);

    step(1, "the members' assembly publishes six appointments; the pantry's node follows the stream");
    let mut pantry = MemberNode::new();
    pantry.receive_records(&assembly, &published.records);
    pantry.receive_heads(&assembly, &published.heads);
    let cp = pantry.reader.checkpoint(&assembly.issuer, STREAM).expect("a checkpoint");
    note(format!("six signed appointment records verified; the reader's checkpoint is head {}", cp.seq));
    assert_eq!(cp.seq, 6, "the reader holds the newest head");
    // ANCHOR: history
    let history = pantry.history(&assembly, &published.heads, &keys);
    // ANCHOR_END: history
    note(format!("coverage the source established: {:?}", history.coverage()));
    assert!(history.coverage().from_genesis && history.coverage().through_head, "the walk reached the role's first head");
    assert_eq!(history.coverage().continuous_suffix, 6, "every term vouched for");

    step(2, "bea, who coordinated terms 2–3 and has rested since, is eligible");
    // ANCHOR: rested
    let bea = eligible_strict(&rules, &history, &pid("bea"), now);
    show("bea", &bea);
    assert_eq!(bea.verdict(), RuleVerdict::Eligible);
    // ANCHOR_END: rested
    assert_eq!(bea.cumulative, Some(RuleVerdict::Eligible), "two terms in all, from the role's first, under three");
    note("her run of two was broken by chidi inside the verified history, and the history starts at the");
    note("role's first term, so her total (two terms) is known — both rules decided, in her favour.");

    step(3, "dana, who coordinated terms 5 and 6, is not eligible for a third in a row");
    // ANCHOR: two-terms
    let dana = eligible_strict(&rules, &history, &pid("dana"), now);
    show("dana", &dana);
    assert_eq!(dana.verdict(), RuleVerdict::Ineligible(Ineligible::ConsecutiveTerms { served: 2, limit: 2 }));
    // ANCHOR_END: two-terms
    note("two in a row meets the limit; someone else learns the role this time.");

    step(4, "unknown is never eligible");
    note("(a) the bakery's node follows the same stream, but term 5's appointment record never reached it");
    let mut bakery = MemberNode::new();
    bakery.receive_records(&assembly, published.records.iter().enumerate().filter(|(i, _)| *i != 4).map(|(_, r)| r));
    bakery.receive_heads(&assembly, &published.heads);
    let gapped = bakery.history(&assembly, &published.heads, &keys);
    note(format!("coverage: {:?}", gapped.coverage()));
    assert_eq!(gapped.coverage().continuous_suffix, 1, "only term 6, after the gap, is vouched for");
    let held: Vec<TermRecord> = (1..=6).filter(|n| *n != 5).map(|n| bakery.appointment(&published.heads[n as usize - 1].head.record).expect("held")).collect();
    // ANCHOR: lenient
    let lenient = eligible(&rules, &held, &pid("dana"), now);
    // ANCHOR_END: lenient
    note(format!("lenient check over the records it holds: {lenient:?} — one visible term, so yes"));
    assert!(lenient.is_ok(), "the lenient check is fooled by the missing record");
    // ANCHOR: gap
    let dana_gapped = eligible_strict(&rules, &gapped, &pid("dana"), now);
    // ANCHOR_END: gap
    show("dana (strict)", &dana_gapped);
    // ANCHOR: gap-answer
    assert!(matches!(dana_gapped.verdict(), RuleVerdict::Unknown(_)), "her run reaches the gap: an earlier term may extend it");
    // ANCHOR_END: gap-answer
    let bea_gapped = eligible_strict(&rules, &gapped, &pid("bea"), now);
    show("bea (strict)", &bea_gapped);
    assert_eq!(bea_gapped.consecutive, Some(RuleVerdict::Eligible), "a gap leaves unknown only what it could change");
    assert!(matches!(bea_gapped.cumulative, Some(RuleVerdict::Unknown(_))), "her total before term 6 is not known");
    assert!(matches!(bea_gapped.verdict(), RuleVerdict::Unknown(_)), "one unknown rule makes the answer unknown");
    note("the gap cannot change bea's run (zero at the head), so that rule stays decided — but the verified");
    note("history no longer starts at the role's first term, so the total before it is not known: unknown.");

    bakery.receive_records(&assembly, [&published.records[4]]);
    let restored = bakery.history(&assembly, &published.heads, &keys);
    let dana_restored = eligible_strict(&rules, &restored, &pid("dana"), now);
    show("dana, once term 5's record arrives", &dana_restored);
    assert!(matches!(dana_restored.verdict(), RuleVerdict::Ineligible(Ineligible::ConsecutiveTerms { .. })));
    let bea_restored = eligible_strict(&rules, &restored, &pid("bea"), now);
    show("bea, once term 5's record arrives", &bea_restored);
    assert_eq!(bea_restored.verdict(), RuleVerdict::Eligible, "with the whole history, her total is decided");

    note("(b) the orchard's node has just joined: every head and record is presented to it, but its");
    note("    reader holds no checkpoint for the stream yet");
    let mut orchard = MemberNode::new();
    orchard.receive_records(&assembly, &published.records);
    let fresh = orchard.history(&assembly, &published.heads, &keys);
    note(format!("coverage: {:?}", fresh.coverage()));
    assert_eq!(fresh.coverage().continuous_suffix, 0, "the head is the reader's own — presented heads do not supply it");
    let bea_fresh = eligible_strict(&rules, &fresh, &pid("bea"), now);
    show("bea (orchard)", &bea_fresh);
    assert!(matches!(bea_fresh.verdict(), RuleVerdict::Unknown(_)), "no checkpoint: nothing is current, so nothing is decided");
    note("a presenter cannot make the history look current; the orchard decides once its reader advances.");

    step(5, "the assembly's first signing key is revoked (a lost laptop) — in a hand-built key view");
    note("the revocation is written into this node's key view by hand (`MemberKeys::revoked`), not learned");
    note("through the identity path a deployment uses (`GossipAgent::knowledge_member_keys`, `compliance`).");
    // ANCHOR: revoked
    let after_revocation = assembly.key_view(&[&assembly.first_key]);
    let history = pantry.history(&assembly, &published.heads, &after_revocation);
    // ANCHOR_END: revoked
    note(format!("pantry (checkpoint on head 6, under the current key): {:?}", history.coverage()));
    assert!(history.coverage().from_genesis && history.coverage().through_head, "terms 1–3 still count");
    assert_eq!(history.coverage().continuous_suffix, 6);
    assert_eq!(eligible_strict(&rules, &history, &pid("dana"), now), dana, "the same verdict after revocation");
    note("heads 1–3 were signed under the revoked key, but head 4 — under the current key — committed to");
    note("them by digest, so the role's history does not end at the revocation.");
    let mut early = MemberNode::new();
    early.receive_records(&assembly, &published.records);
    early.receive_heads(&assembly, &published.heads[..3]);
    let early_history = early.history(&assembly, &published.heads, &after_revocation);
    note(format!("a reader still on head 3 (under the revoked key): {:?}", early_history.coverage()));
    assert_eq!(early_history.coverage().continuous_suffix, 0, "a checkpoint under a revoked key vouches for nothing");
    assert!(matches!(eligible_strict(&rules, &early_history, &pid("bea"), now).verdict(), RuleVerdict::Unknown(_)));

    step(6, "bea takes term 7 once she has read the handover journal");
    let mut journal = HandoverJournal::new();
    journal.record(JournalEntry {
        term: tid(6),
        author: pid("dana"),
        at_ms: 7 * TERM - DAY,
        kind: EntryKind::Observation,
        text: "the orchard's Saturday drop moved to 9am; the dairy invoices are two weeks behind".into(),
    });
    let mut incoming = Successor::new();
    // ANCHOR: ready
    let unread = ready(&incoming, &journal, &bea);
    note(format!("before reading: {:?}", unread.as_ref().map_err(ToString::to_string)));
    assert!(matches!(unread, Err(NotReadyStrict::Unread(_))), "reading comes first");
    incoming.read_through(journal.len());
    let ok = ready(&incoming, &journal, &bea);
    // ANCHOR_END: ready
    note(format!("after reading: {:?}", ok.as_ref().map_err(ToString::to_string)));
    assert!(ok.is_ok(), "read, and eligible on history the source vouched for");
    let unknown = ready(&incoming, &journal, &bea_fresh);
    assert!(matches!(unknown, Err(NotReadyStrict::HistoryUnknown(_))), "an unknown verdict never makes anyone ready");

    step(7, "what this demonstration does not establish");
    note("· that the assembly published every appointment there was — the source vouches for the chain it holds");
    note("· that a reader has heard the newest head — \"current\" means as of this reader's checkpoint");
    note("· gossip delivery — records and heads are handed over in-process here");
    note("· a revocation reaching the node through the identity path — act 5's key view is built by hand");
    note("· the cooling-off rule — it would contradict this co-op's two-in-a-row; the eligibility tests show it");

    println!("\nAll assertions passed.");
}
