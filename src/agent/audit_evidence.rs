//! **A node's audit log as a file that proves itself** ([`evidence`], [`verify_evidence`]; `docs/operations/audit.md`). It holds the records and
//! checkpoints of one stream, the certificates of the keys that signed them, the revocations of those keys, and the notes other nodes wrote on
//! the stream with their certificates. **Whoever checks it needs the file and the CA's certificate and nothing else:** [`verify_evidence`] takes
//! the text and the certificates, and reads no file, no clock, no network and no setting.
//!
//! **The maker of the file is not trusted.** Nothing in the file is believed for being in it: a record by its signature, a key by the CA, a
//! note by its witness's newest key in the file. What the maker can do is leave things out, and no file can show that, so the report says it
//! ([`EvidenceReport::not_shown`]).
//!
//! One JSON object a line: the header, then the parts, then a last line with the number of parts, so that a file cut short is seen.

use super::audit::{AuditSigners, AuditVerifyError, SignedAuditCheckpoint, SignedAuditRecord};
use super::audit_history::{judge_with, AuditKeyState, Signers};
use super::audit_witness::{read, WitnessNote};
use super::revocation_record::SignedRevocation;
use super::TaskCtx;
use crate::node_id::NodeId;
use base64::Engine as _;
use mycelium_core::removal::KeyEnd;
use mycelium_core::sig::PublicKey;
use mycelium_core::tls::node_record::NodeRecord;
use mycelium_core::tls::ca_revocation::SignedCaRevocation;
use mycelium_core::tls::{utc, FleetProfile, RecordCheck};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

/// The `schema` of the header.
pub const EVIDENCE_SCHEMA: &str = "mycelium.audit-evidence/1";

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

#[derive(Serialize, Deserialize)]
struct Header {
    schema: String,
    /// Whose stream it is.
    node: String,
    /// Who made the file and when. Nobody signs this, and nothing rests on it.
    made_by: String,
    made_at_ms: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Part {
    Record(String),
    Checkpoint(String),
    /// A node's certificate record, the stream's owner's or a witness's.
    Certificate(String),
    /// A key a node has ended itself.
    Revocation(String),
    /// A key the CA has ended.
    CaRevocation(String),
    /// A record of another node's stream that says what it saw of this one.
    Note(String),
    End { parts: usize },
}

/// `node`'s stream as this node holds it, as an evidence file.
pub(crate) fn evidence(ctx: &TaskCtx, node: &NodeId) -> String {
    let mut parts: Vec<Part> = Vec::new();
    let keys = |node: &NodeId, parts: &mut Vec<Part>| {
        parts.extend(super::audit_history::signers(ctx, node).certificates().map(|c| Part::Certificate(B64.encode(c))));
        parts.extend(super::revocation::counted_revocations(ctx, node).iter().map(|r| Part::Revocation(B64.encode(r.encode()))));
        parts.extend(ctx.identity_ledger.ca_ended.records(node).iter().map(|r| Part::CaRevocation(B64.encode(r.encode()))));
    };
    keys(node, &mut parts);
    let notes = super::audit_history::notes_now(ctx, node);
    let witnesses: BTreeSet<String> = notes.iter().map(|n| n.witness.to_string()).collect();
    witnesses.iter().filter_map(|w| w.parse().ok()).for_each(|w: NodeId| keys(&w, &mut parts));
    let at: BTreeSet<(String, u64)> = notes.iter().map(|n| (n.witness.to_string(), n.note_seq)).collect();
    for (witness, seq) in at {
        let stored = witness.parse().ok().and_then(|w| ctx.kv_state.store.pin().get(super::audit::audit_key(&w, seq).as_str()).and_then(|e| e.data.clone()));
        parts.extend(stored.map(|bytes| Part::Note(B64.encode(bytes))));
    }
    parts.extend(super::audit::stored_checkpoints(ctx, node).iter().map(|c| Part::Checkpoint(B64.encode(c.encode()))));
    parts.extend(super::audit::read_stream(ctx, node).iter().map(|r| Part::Record(B64.encode(r.encode()))));
    let header = Header { schema: EVIDENCE_SCHEMA.into(), node: node.to_string(), made_by: ctx.node_id.to_string(), made_at_ms: mycelium_core::sim_seam::wall_now_ms() };
    let mut out = serde_json::to_string(&header).unwrap_or_default();
    out.push('\n');
    let end = Part::End { parts: parts.len() };
    for part in parts.iter().chain([&end]) {
        out.push_str(&serde_json::to_string(part).unwrap_or_default());
        out.push('\n');
    }
    out
}

/// A key that signed something in the file, and the CA it stands under.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EvidenceSigner {
    pub node: String,
    /// The Ed25519 key, hex.
    pub key: String,
    pub first_issued_ms: u64,
    /// `newest`, `past`, `retired` or `stolen`, by what the file holds.
    pub state: &'static str,
    /// The time from which it was called stolen.
    pub stolen_since_ms: Option<u64>,
    /// Which of the CA certificates given issued it (its generation and digest).
    pub ca: String,
}

/// A witness's note, as the file shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EvidenceNote {
    pub witness: String,
    pub seq: u64,
    pub at_ms: u64,
    /// Whether the record at that seq is the one it saw.
    pub agrees: bool,
    /// Whether what it saw is of a second history that the node has explained.
    pub explained: bool,
    /// Whether there is no record at that seq in the file, though the file begins at or below it: it was taken out, or the file ends too early.
    pub missing: bool,
}

/// A second history the node says was its own too ([`BRANCH_TARGET`](super::audit_start::BRANCH_TARGET)).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EvidenceBranch {
    pub seq: u64,
    pub reason: String,
    pub asked_by: String,
    pub said_at_seq: u64,
}

/// What an evidence file shows ([`verify_evidence`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EvidenceReport {
    pub node: String,
    pub fleet: String,
    pub records: usize,
    pub first_seq: Option<u64>,
    pub last_seq: Option<u64>,
    /// The content hash of the last record, hex.
    pub last_hash: Option<String>,
    /// When the last record is dated, Unix ms.
    pub last_at_ms: Option<u64>,
    /// How many records stand, on which basis, and how many do not and why (`attested:witnessed`, `unattested:not_signed`).
    pub standing: BTreeMap<String, u64>,
    /// The seqs that do not follow on from the one before: something is missing there, or was replaced.
    pub breaks: Vec<u64>,
    /// The lowest seq from which two histories both have support.
    pub conflict_from_seq: Option<u64>,
    /// The second histories the node has explained: the log is not one plain history from there.
    pub explained_branches: Vec<EvidenceBranch>,
    pub signers: Vec<EvidenceSigner>,
    /// How many certificates in the file no CA given has issued.
    pub unknown_certificates: usize,
    pub notes: Vec<EvidenceNote>,
    /// How many notes in the file count for nothing, by why.
    pub notes_not_counted: BTreeMap<String, u64>,
    /// The seq up to which a checkpoint of the node says the log went, though the file ends before.
    pub missing_up_to: Option<u64>,
    /// The nodes that have a newer key than those whose certificates are in the file, as a revocation in it shows.
    pub newer_keys_left_out: Vec<String>,
    /// The highest seq a witness saw of this history.
    pub noted_up_to: Option<u64>,
    /// In plain words, what this file does not show.
    pub not_shown: Vec<String>,
}

impl EvidenceReport {
    /// Whether every record in the file stands and follows on from the one before it, and no witness saw another history that the node has not explained. **On what basis they stand is
    /// in [`standing`](Self::standing)**, and what the file cannot show in [`not_shown`](Self::not_shown).
    pub fn holds(&self) -> bool {
        self.records > 0 && self.missing_up_to.is_none() && self.breaks.is_empty() && self.conflict_from_seq.is_none() && self.notes.iter().all(|n| n.agrees || n.explained) && self.standing.keys().all(|k| k.starts_with("attested:"))
    }

    /// The report for a person to read.
    pub fn text(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "Audit log of {}, fleet {}", self.node, self.fleet);
        match (self.first_seq, self.last_seq, self.last_at_ms, &self.last_hash) {
            (Some(a), Some(b), Some(at), Some(hash)) => {
                let _ = writeln!(o, "{} records, seq {a} to {b}; the last is dated {} and has the hash {hash}", self.records, utc(at));
            }
            _ => o.push_str("no record\n"),
        }
        o.push_str(if self.holds() { "\nEVERY RECORD IN THE FILE STANDS, and each follows on from the one before it. On what basis:\n" } else { "\nTHIS DOES NOT HOLD AS A WHOLE:\n" });
        let who: BTreeSet<&str> = self.notes.iter().filter(|n| n.agrees).map(|n| n.witness.as_str()).collect();
        for (standing, n) in &self.standing {
            let _ = match standing.as_str() {
                "attested:witnessed" => writeln!(o, "  {n:>8}  {} other node(s) of the fleet say(s) so, and nobody else: {}", who.len(), who.iter().copied().collect::<Vec<_>>().join(", ")),
                other => writeln!(o, "  {n:>8}  {}", in_words(other)),
            };
        }
        if let Some(seq) = self.missing_up_to {
            let _ = writeln!(o, "  RECORDS ARE MISSING AT THE END: a checkpoint of the node says that its log went on to seq {seq}");
        }
        if !self.breaks.is_empty() {
            let _ = writeln!(o, "  the record at seq {} does not follow on from the one before it: something is missing there, or was replaced", list(&self.breaks));
        }
        if let Some(seq) = self.conflict_from_seq {
            let _ = writeln!(o, "  from seq {seq} on there are two histories");
        }
        for b in &self.explained_branches {
            let clean = |s: &str| s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
            let _ = writeln!(o, "  EXPLAINED BRANCH AT SEQ {}: the node signed a second history, and says why in record {}: \"{}\" (asked by {})", b.seq, b.said_at_seq, clean(&b.reason), clean(&b.asked_by));
        }
        o.push_str("\nWho signed, and under which CA:\n");
        for s in &self.signers {
            let state = match (s.state, s.stolen_since_ms) {
                ("stolen", Some(at)) => format!("called stolen since {}", utc(at)),
                ("newest", _) => "the newest key of the node in this file".into(),
                ("retired", _) => "replaced by the node".into(),
                (other, _) => other.to_string(),
            };
            let _ = writeln!(o, "  {}  key {}…  first certified {}  {state}\n      under {}", s.node, &s.key[..16.min(s.key.len())], utc(s.first_issued_ms), s.ca);
        }
        if self.unknown_certificates > 0 {
            let _ = writeln!(o, "  {} certificate(s) in the file are under none of the CA certificates given: pass the fleet's earlier one too, with another --ca", self.unknown_certificates);
        }
        o.push_str("\nWho says that they saw it:\n");
        if self.notes.is_empty() {
            o.push_str("  nobody\n");
        }
        for n in &self.notes {
            let _ = writeln!(o, "  {} saw it up to seq {} at {}{}", n.witness, n.seq, utc(n.at_ms), match (n.agrees, n.explained) { (true, _) => "", (_, true) => ": another record, of the explained branch", _ if n.missing => ": THAT RECORD IS NOT IN THIS FILE", _ => ": ANOTHER record than the one in this file" });
        }
        for (why, n) in &self.notes_not_counted {
            let _ = writeln!(o, "  {n} note(s) count for nothing: {why}");
        }
        o.push_str("\nWhat this file does not show:\n");
        for line in &self.not_shown {
            let _ = writeln!(o, "  - {line}");
        }
        o
    }
}

fn list(seqs: &[u64]) -> String {
    let shown: Vec<String> = seqs.iter().take(8).map(u64::to_string).collect();
    if seqs.len() > 8 { format!("{} and {} more", shown.join(", "), seqs.len() - 8) } else { shown.join(", ") }
}

fn in_words(standing: &str) -> &'static str {
    match standing {
        "attested:current_key" => "signed by the node's newest key in this file",
        "attested:linked_by_current_key" => "signed by an older key, and linked by a record or checkpoint under the newest: the node itself stands by it",
        "attested:own_word" => "its key was called stolen since, and ONLY THE NODE'S OWN newer key vouches for it",
        "unattested:not_signed" => "NOT SIGNED by any key the CA certified for the node",
        "unattested:signer_unknown" => "signed, under a certificate that none of the CA certificates given has issued: not checked",
        "unattested:not_linked" => "signed by an older key, and nothing shows that it was while the key was good",
        "unattested:after_key_ended" => "dated after its key was replaced or called stolen",
        "unattested:key_stolen" => "signed with a key called stolen, and nothing shows that it was there before",
        "conflict:two_branches" => "two histories have support here",
        _ => "a standing this version has no words for",
    }
}

struct Ca {
    name: String,
    check: RecordCheck,
    profile: FleetProfile,
}

/// The keys of one node, from the certificates and revocations in the file.
#[derive(Default)]
struct Keys {
    /// The certificate record of each key, and which CA it stands under.
    certified: Vec<(Vec<u8>, usize)>,
    unchecked: Vec<PublicKey>,
}

/// **Check an evidence file** against the CA certificates (DER) its reader trusts: the fleet's, and an earlier one of it where the history goes back
/// that far. `Err` where the text is no evidence file, or is cut short; what a readable one shows is the report's to say.
pub fn verify_evidence(text: &str, ca_certs: &[Vec<u8>]) -> Result<EvidenceReport, String> {
    let mut lines = text.lines().enumerate();
    let header: Header = lines.next().and_then(|(_, l)| serde_json::from_str(l).ok()).ok_or("this is not an audit evidence file")?;
    if header.schema != EVIDENCE_SCHEMA {
        return Err(format!("this file is `{}`, and this version reads `{EVIDENCE_SCHEMA}`", header.schema.chars().filter(|c| !c.is_control()).take(64).collect::<String>()));
    }
    let node: NodeId = header.node.parse().map_err(|_| "the header names no node")?;
    // All of one fleet, or none of this means anything.
    let fleet = RecordCheck::new(ca_certs)?.fleet();
    let cas: Vec<Ca> = ca_certs.iter().map(|c| {
        let profile = mycelium_core::tls::fleet_profile(c).map_err(|e| e.to_string())?;
        let digest: String = mycelium_core::tls::sha256(c).iter().take(8).map(|b| format!("{b:02x}")).collect();
        Ok(Ca { name: format!("the fleet's CA of generation {}, certificate sha256 {digest}…", profile.generation), check: RecordCheck::new(std::slice::from_ref(c))?, profile })
    }).collect::<Result<_, String>>()?;

    let (mut records, mut checkpoints, mut said): (Vec<SignedAuditRecord>, Vec<SignedAuditCheckpoint>, Vec<SignedAuditRecord>) = Default::default();
    let (mut certificates, mut revocations, mut by_ca): (Vec<Vec<u8>>, Vec<SignedRevocation>, Vec<SignedCaRevocation>) = Default::default();
    let (mut parts, mut end) = (0usize, None);
    for (i, line) in lines {
        let bad = |why: &str| format!("line {}: {why}", i + 1);
        if end.is_some() {
            return Err(bad("there is more after the file's last line"));
        }
        let decode = |s: &str| B64.decode(s).map_err(|_| bad("it is not base64"));
        let part: Part = serde_json::from_str(line).map_err(|_| bad("it is no part of an evidence file"))?;
        parts += 1;
        match part {
            Part::Record(s) => records.push(SignedAuditRecord::decode(&decode(&s)?).ok_or_else(|| bad("it is not an audit record"))?),
            Part::Note(s) => said.push(SignedAuditRecord::decode(&decode(&s)?).ok_or_else(|| bad("it is not an audit record"))?),
            Part::Checkpoint(s) => checkpoints.push(SignedAuditCheckpoint::decode(&decode(&s)?).ok_or_else(|| bad("it is not a checkpoint"))?),
            Part::Certificate(s) => certificates.push(decode(&s)?),
            Part::Revocation(s) => revocations.push(SignedRevocation::decode(&decode(&s)?).map_err(|e| bad(e.code()))?),
            Part::CaRevocation(s) => by_ca.push(SignedCaRevocation::decode(&decode(&s)?).map_err(|e| bad(&e))?),
            Part::End { parts: n } => {
                parts -= 1;
                end = Some(n);
            }
        }
    }
    match end {
        Some(n) if n == parts => {}
        Some(n) => return Err(format!("the file says it has {n} parts and has {parts}")),
        None => return Err("the file is cut short: its last line is missing".into()),
    }

    // The keys: each under the CA that issued it.
    let mut keys: HashMap<NodeId, Keys> = HashMap::new();
    let mut unknown_certificates = 0;
    for bytes in certificates {
        let Ok(r) = NodeRecord::parse(&bytes) else {
            unknown_certificates += 1;
            continue;
        };
        let owners: Vec<NodeId> = std::iter::once(&node).chain(said.iter().map(|s| &s.record.node_id)).filter(|n| r.identity.node_uris.contains(&mycelium_core::tls::node_uri(n))).cloned().collect();
        let Some(owner) = owners.into_iter().next() else { continue };
        let of = keys.entry(owner).or_default();
        match cas.iter().position(|ca| ca.check.as_issued(&r).is_ok()) {
            Some(ca) => of.certified.push((bytes.clone(), ca)),
            None => {
                unknown_certificates += 1;
                of.unchecked.extend(PublicKey::from_bytes(mycelium_core::sig::Suite::Ed25519, &r.identity.key));
            }
        }
    }
    let ca_keys: Vec<PublicKey> = cas.iter().map(|ca| ca.profile.key.clone()).collect();
    let mut ended: HashMap<(NodeId, [u8; 32]), KeyEnd> = HashMap::new();
    let mut end_key = |node: &NodeId, key: [u8; 32], end: KeyEnd| {
        ended.entry((node.clone(), key)).and_modify(|had| *had = had.and(end)).or_insert(end);
    };
    for r in by_ca.iter().filter(|r| r.verify(fleet, &ca_keys)) {
        end_key(&r.revocation.node_id, r.revocation.revoked_key, r.end());
    }
    let stolen_by_ca: BTreeSet<[u8; 32]> = by_ca.iter().filter(|r| r.verify(fleet, &ca_keys) && r.end().stolen.is_some()).map(|r| r.revocation.revoked_key).collect();
    for r in revocations.iter().filter(|r| r.verify_signature(fleet)) {
        // The key certified later has the say, and both certificates are in the revocation.
        let genuine = |bytes: &[u8]| {
            let c = NodeRecord::parse(bytes).ok()?;
            let ours = c.identity.node_uris.contains(&mycelium_core::tls::node_uri(&r.revocation.node_id)) && cas.iter().any(|ca| ca.check.as_issued(&c).is_ok());
            ours.then_some((c.identity.key, c.first_issued_ms))
        };
        if let (Some((by, by_first)), Some((key, first))) = (genuine(&r.revoker_record), genuine(&r.revoked_record))
            && by == r.revoker()
            && key == r.revocation.revoked_key
            && by_first > first
            && !stolen_by_ca.contains(&by)
        {
            end_key(&r.revocation.node_id, key, r.end());
        }
    }
    // A revocation shows the certificate of the key that made it: a key the file may say nothing else of.
    let revokers: Vec<(NodeId, [u8; 32], u64)> = revocations.iter().filter(|r| r.verify_signature(fleet)).filter_map(|r| {
        let c = NodeRecord::parse(&r.revoker_record).ok()?;
        let ours = c.identity.node_uris.contains(&mycelium_core::tls::node_uri(&r.revocation.node_id)) && c.identity.key == r.revoker() && cas.iter().any(|ca| ca.check.as_issued(&c).is_ok());
        ours.then(|| (r.revocation.node_id.clone(), c.identity.key, c.first_issued_ms))
    }).collect();
    let signers_of = |node: &NodeId| {
        let none = Keys::default();
        let of = keys.get(node).unwrap_or(&none);
        let certified = of.certified.iter().map(|(bytes, _)| bytes.as_slice());
        Signers::from_records(fleet, certified, of.unchecked.clone(), &|key| ended.get(&(node.clone(), *key)).copied())
    };

    // The notes: each under its witness's newest key in the file.
    let mut notes: Vec<WitnessNote> = Vec::new();
    let mut notes_not_counted: BTreeMap<String, u64> = BTreeMap::new();
    let mut counts_not = |why: &str, n: usize| {
        if n > 0 {
            *notes_not_counted.entry(why.into()).or_default() += n as u64;
        }
    };
    for s in &said {
        let of = signers_of(&s.record.node_id);
        let on_it: Vec<WitnessNote> = read(&s.record, [0; 32]).into_iter().filter(|(stream, _)| *stream == node).map(|(_, n)| n).collect();
        match of.of_record(s) {
            _ if s.record.node_id == node => counts_not("the node is no witness of itself", on_it.len().max(1)),
            _ if on_it.is_empty() => counts_not("it says nothing of this log", 1),
            None => counts_not("no key that the CA certified for its witness signed it", on_it.len()),
            Some(k) if k.state != AuditKeyState::Current => counts_not("its witness signed it with a key that is not its newest in this file", on_it.len()),
            Some(k) => {
                let key = k.key;
                notes.extend(on_it.into_iter().map(|n| WitnessNote { key, ..n }));
            }
        }
    }
    notes.sort_by_key(|n| (n.at_ms, n.seq));

    records.sort_by_key(|r| r.record.seq);
    if records.windows(2).any(|w| w[0].record.seq == w[1].record.seq) {
        return Err("the file holds two records at one seq".into());
    }
    let owner = signers_of(&node);
    let breaks = breaks(&records, &checkpoints, &owner);
    let (first_seq, last) = (records.first().map(|r| r.record.seq), records.last().map(|r| r.record.clone()));
    let count = records.len();
    let judged = judge_with(&node, records, &checkpoints, &owner, &[], &notes);
    let mut standing: BTreeMap<String, u64> = BTreeMap::new();
    for r in &judged.records {
        *standing.entry(format!("{}:{}", r.standing.name(), r.standing.basis())).or_default() += 1;
    }
    // A note on a record that is not here is shown too, unless the file begins above it, as after a pruning.
    let missing = |n: &WitnessNote| judged.held_at(n.seq).is_none() && first_seq.is_none_or(|first| n.seq >= first);
    // With the point that the node explained go the witness's earlier notes on what came before it in the same history.
    let named = |n: &WitnessNote| judged.explained.iter().any(|b| (b.seq, b.content_hash) == (n.seq, n.content_hash));
    let explained = |n: &WitnessNote| named(n) || notes.iter().any(|m| m.witness == n.witness && named(m) && n.seq <= m.seq && n.at_ms <= m.at_ms);
    let dated = |n: &WitnessNote| judged.dated_at(n.seq).is_none_or(|ms| ms <= n.at_ms.saturating_add(super::audit_history::THEFT_MARGIN_MS));
    let (shown, others): (Vec<&WitnessNote>, Vec<&WitnessNote>) = notes.iter().partition(|n| (judged.has(n.seq, &n.content_hash) && dated(n)) || judged.disagreeing.contains(n) || missing(n));
    for n in others {
        counts_not(match judged.held_at(n.seq) {
            None => "it is on a record from before the file begins",
            Some(_) if !dated(n) => "it is dated well before the record it is on",
            Some(_) => "the record it is on does not stand",
        }, 1);
    }
    let evidence_notes: Vec<EvidenceNote> = shown.into_iter()
        .map(|n| {
            let agrees = judged.held_at(n.seq) == Some(n.content_hash);
            EvidenceNote { witness: n.witness.to_string(), seq: n.seq, at_ms: n.at_ms, agrees, explained: !agrees && explained(n), missing: missing(n) }
        })
        .collect();
    let mut signers: Vec<EvidenceSigner> = Vec::new();
    for n in std::iter::once(node.clone()).chain(notes.iter().map(|n| n.witness.clone()).collect::<std::collections::HashSet<_>>()) {
        for s in signers_of(&n).all() {
            let ca = keys.get(&n).and_then(|k| k.certified.iter().find(|(bytes, _)| bytes.as_slice() == s.certificate())).map(|(_, ca)| cas[*ca].name.clone()).unwrap_or_default();
            signers.push(EvidenceSigner {
                node: n.to_string(),
                key: s.key.iter().map(|b| format!("{b:02x}")).collect(),
                first_issued_ms: s.first_issued_ms(),
                state: match s.state {
                    AuditKeyState::Current => "newest",
                    AuditKeyState::Past => "past",
                    AuditKeyState::Retired => "retired",
                    AuditKeyState::Stolen => "stolen",
                },
                stolen_since_ms: s.stolen_since_ms(),
                ca,
            });
        }
    }
    let names = std::iter::once(&node).chain(said.iter().map(|s| &s.record.node_id)).map(|n| n.to_string()).collect::<BTreeSet<_>>();
    let newer_keys_left_out: Vec<String> = names.into_iter().filter(|name| {
        let Ok(n) = name.parse::<NodeId>() else { return false };
        let newest = signers_of(&n).all().iter().map(|s| s.first_issued_ms()).max();
        revokers.iter().any(|(of, key, first)| *of == n && newest.is_none_or(|newest| *first > newest) && !signers_of(&n).all().iter().any(|s| s.key == *key))
    }).collect();
    let noted_up_to = evidence_notes.iter().filter(|n| n.agrees).map(|n| n.seq).max();
    let mut report = EvidenceReport {
        node: node.to_string(),
        fleet: fleet.to_string(),
        records: count,
        first_seq,
        last_seq: last.as_ref().map(|r| r.seq),
        last_hash: last.as_ref().map(|r| r.content_hash().iter().map(|b| format!("{b:02x}")).collect()),
        last_at_ms: last.as_ref().map(|r| mycelium_core::hlc::physical_ms(r.hlc)),
        standing,
        breaks,
        conflict_from_seq: judged.conflict,
        explained_branches: judged.explained.iter().map(|b| EvidenceBranch { seq: b.seq, reason: b.reason.clone(), asked_by: b.asked_by.clone(), said_at_seq: b.said_at_seq }).collect(),
        signers,
        unknown_certificates,
        notes: evidence_notes,
        notes_not_counted,
        missing_up_to: judged.seen_beyond,
        newer_keys_left_out,
        noted_up_to,
        not_shown: Vec::new(),
    };
    report.not_shown = not_shown(&report, &header);
    Ok(report)
}

/// The seqs whose record does not name the one before it by its hash. The first record of the file follows on from nothing, unless it is the first of
/// all or a checkpoint of the node stands there.
fn breaks(records: &[SignedAuditRecord], checkpoints: &[SignedAuditCheckpoint], owner: &Signers) -> Vec<u64> {
    let signers: AuditSigners = owner.ed25519();
    let Some(first) = records.first() else { return Vec::new() };
    let anchored = checkpoints.iter().any(|c| c.checkpoint.checkpoint_seq == first.record.seq && c.checkpoint.prev_hash == first.record.prev_hash && owner.of_checkpoint(c).is_some());
    let mut out: Vec<u64> = records.windows(2).filter(|w| w[1].record.prev_hash != w[0].record.content_hash()).map(|w| w[1].record.seq).collect();
    if first.record.seq > 0 && !anchored {
        out.insert(0, first.record.seq);
    }
    if first.record.seq == 0
        && let Err(AuditVerifyError::BrokenLink { seq: 0 }) = super::audit::verify_chain(&records[..1], &first.record.node_id, &signers, 0, [0; 32])
    {
        out.insert(0, 0);
    }
    out
}

fn not_shown(r: &EvidenceReport, header: &Header) -> Vec<String> {
    let mut out = vec![format!(
        "That it is complete. {} made it, and whoever makes such a file can leave out later records, a key that was called stolen since, or notes that \
         disagree. Get one from a second node, and compare the last seq and its hash.",
        header.made_by.chars().filter(|c| !c.is_control()).take(80).collect::<String>()
    )];
    out.push("That a signer, or a witness, has no newer key. The newest key in the file is taken for the one it signs with now; a file without a newer certificate shows nothing of it.".into());
    for name in &r.newer_keys_left_out {
        out.push(format!("WHOSE KEY IS CURRENT, FOR {name}: a revocation in the file was made with a newer key of it, and that key's certificate was left out."));
    }
    match (r.noted_up_to, r.last_seq) {
        (Some(noted), Some(last)) if last > noted => out.push(format!("That anybody but {} saw the records from seq {} on: the last witness saw it up to seq {noted}.", r.node, noted + 1)),
        (None, Some(_)) => out.push(format!("That anybody but {} saw any of it: no witness's note is in the file.", r.node)),
        _ => {}
    }
    let witnesses: BTreeSet<&str> = r.notes.iter().filter(|n| n.agrees).map(|n| n.witness.as_str()).collect();
    if !witnesses.is_empty() {
        out.push(format!("That the witnesses tell the truth. It is the word of {} other node(s) of the same fleet, under the same CA.", witnesses.len()));
    }
    if r.first_seq.is_some_and(|s| s > 0) {
        out.push(format!("What was recorded before seq {}: those records are not in the file.", r.first_seq.unwrap_or(0)));
    }
    if r.signers.iter().any(|s| s.state == "stolen") {
        out.push("That the time given for the theft is right. If the key was taken earlier, what was written with it in between looks good here.".into());
    }
    out.push("The time of anything exactly. Each time is the word of the machine that wrote it, by its own clock.".into());
    out.push(format!("That what the records say happened, or that all that happened was recorded. It shows what {} wrote down, and that this was not changed since.", r.node));
    out.push("Anything at all, if the CA's own key was stolen: whoever has it can certify any key for any node.".into());
    out
}

#[cfg(test)]
#[path = "audit_evidence_tests.rs"]
mod tests;
