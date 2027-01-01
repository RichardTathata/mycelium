//! `mycelium explain --correlation <id> <files…>` and `mycelium explain --closure <hash> <files…>` (adopter-surface
//! X4): one run's records as one chain across the files given, and the dependency closure of one record.
//!
//! **Sources.** An evidence journal (`evidence.log`: the node-local, fsynced journal of `AeEvidence` records, read
//! with the journal module's `read_journal`) and a decision trace (`decisions.jsonl`: one `DecisionRecord` per line,
//! with `decisions.stats.json` beside it when the sink's counters were written). A file is read as a trace when its
//! first line parses as a JSON object; otherwise as a journal. Every record's identity is the content hash of its
//! bytes as written — a journal frame's body, a trace line without its newline — which is the hash an evidence
//! record's `journal_sha256` cites and the hash a `parent` names ([`crate::causal::content_hash`]).
//!
//! **Authoritative over the journal, best-effort over the trace.** The journal never drops a record; the decision
//! sink is lossy by design (`try_lock`, the newest dropped at either bound, counted). A `parent` that names a record
//! in none of the files is a **hole**, printed with the sink counters of every trace given, since a dropped decision
//! is one of the things it may be; a record the operator pruned or crypto-shredded is another, and a journal not
//! handed to the reader a third. The reader names the hole and never fills it.
//!
//! **Three words, the trace's own.** A line is *captured* when the record carries the field itself; *reconstructed*
//! when the reader joined it by `operation_id` **and `attempt_id`** to a record of the same attempt that carries it (an
//! execution record beside its decision); *unattributable* when the record carries no id the reader can use. A record
//! of the same operation and another attempt — a retry, or one naming no attempt beside one that names it — is not
//! joined: it is counted beside the chain (ER32, R7-02; the join read `operation_id` alone before).
//!
//! **A record's index** is its position in its file, from 0 — a trace's line, a journal's frame — counting every line
//! or frame, parsed or not (ER32, R7-08; it counted accepted records before, so one unparsed line shifted the rest).
//!
//! **Order.** By event time where a record has one (`at_ms`), by file order where it has none; the output says
//! which. No clock is read here.
//!
//! **Bounds.** A closure stops at a federation edge (`gateway:federation/call` is the leaf and is printed as a
//! boundary: a partner's journals are private and trust does not compose) and visits each record once — a cycle
//! cannot arise from content hashes, and a hostile file's free-text parent is a hole, not a loop. A closure computed
//! over fewer journals than the records name nodes says so in its first line: it is incomplete.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent::causal::content_hash;

/// The schema id printed at the head of each rendering.
pub const SCHEMA: &str = "mycelium.closure/1";

/// The footer both renderings carry: how records are ordered, and how far each source is to be trusted.
const ORDER_NOTE: &str = "event time where a record has one, file order where it has none. The journal is authoritative; the trace is best-effort (its sink drops and counts). A KV receipt is not journaled and joins only by operation id.";

/// The enforcement point whose records are a closure's boundary.
const FEDERATION_EDGE: &str = "gateway:federation/call";

/// Where a record came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    /// An evidence journal: authoritative, never lossy.
    Journal,
    /// A decision trace: best-effort, the sink drops and counts.
    Trace,
}

impl SourceKind {
    fn word(self) -> &'static str {
        match self {
            SourceKind::Journal => "journal",
            SourceKind::Trace => "trace",
        }
    }
}

/// One record, as the reader joins it.
#[derive(Clone, Debug)]
pub struct Record {
    pub source: SourceKind,
    /// The file it was read from, as given.
    pub file: String,
    /// Its position in that file, from 0: a trace's line (blank lines included), a journal's frame — every one counted,
    /// parsed or not, duplicate or not.
    pub index: usize,
    /// The content hash of its bytes as written.
    pub hash: String,
    /// `true` when an earlier file already held this record (the same bytes): listed once, counted here.
    pub duplicate: bool,
    /// `decided` / `execution` / `correction` for evidence; the rule id for a decision.
    pub kind: String,
    pub correlation: Option<String>,
    pub parent: Option<String>,
    pub operation_id: Option<String>,
    pub attempt_id: Option<String>,
    pub at_ms: Option<u64>,
    /// The node that wrote it: an evidence record's `node` (the enforcing node, as it names itself), a decision's `node`.
    pub node: Option<String>,
    /// The enforcement point, for evidence.
    pub enforcement_point: Option<String>,
    /// One line of what it says.
    pub summary: String,
}

/// One run's chain as [`Corpus::chain_rows`] finds it.
struct ChainRows {
    /// Each row's record index and mark.
    rows: Vec<(usize, &'static str)>,
    /// Records of the chain's operations carrying a different correlation.
    other_correlation: usize,
    /// Records of the chain's operations, carrying no correlation, of an attempt no captured record names (ER32).
    other_attempt: usize,
}

/// A file the reader loaded.
#[derive(Clone, Debug)]
pub struct FileInfo {
    pub path: String,
    pub kind: SourceKind,
    pub records: usize,
    /// Lines that did not parse (a trace) or frames that were not evidence JSON (a journal) — counted, never skipped silently.
    pub unparsed: usize,
    /// Records an earlier file already held, byte for byte: a copied journal counts as no journal of its own.
    pub duplicates: usize,
    /// The sink's counters from `decisions.stats.json` beside a trace, when present: records dropped, by reason.
    pub dropped: Option<BTreeMap<String, u64>>,
}

/// The shortest hash prefix [`Corpus::resolve`] accepts — eight hex characters, 32 bits.
pub const MIN_HASH_PREFIX: usize = 8;

/// Every record the files given hold, joined.
#[derive(Clone, Debug, Default)]
pub struct Corpus {
    pub records: Vec<Record>,
    pub files: Vec<FileInfo>,
    by_hash: HashMap<String, usize>,
}

impl Corpus {
    /// Read every path. A path that cannot be read is an error naming it; a file whose contents do not parse
    /// contributes its parse count and nothing else.
    pub fn load(paths: &[PathBuf]) -> std::io::Result<Corpus> {
        let mut corpus = Corpus::default();
        for p in paths {
            let bytes = std::fs::read(p).map_err(|e| std::io::Error::new(e.kind(), format!("{}: {e}", p.display())))?;
            let given = p.display().to_string();
            if looks_like_journal(&bytes) {
                // The journal mechanism is in every build (the rights ledger uses it); the evidence profile is not.
                let frames = crate::agent::journal::read_journal(p)?;
                corpus.add_journal(&given, &frames);
            } else {
                let text = String::from_utf8_lossy(&bytes);
                let stats = sibling_stats(p);
                corpus.add_trace(&given, &text, stats);
            }
        }
        Ok(corpus)
    }

    /// A trace from its text (one record per line); `dropped` is the sink's counters when known.
    pub fn add_trace(&mut self, file: &str, text: &str, dropped: Option<BTreeMap<String, u64>>) {
        let (mut n, mut unparsed, mut duplicates) = (0usize, 0usize, 0usize);
        for (at, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(v) if v.is_object() => {
                    let hash = content_hash(line.as_bytes());
                    if self.push(record_of(SourceKind::Trace, file, at, hash, &v)) { n += 1 } else { duplicates += 1 }
                }
                _ => unparsed += 1,
            }
        }
        self.files.push(FileInfo { path: file.into(), kind: SourceKind::Trace, records: n, unparsed, duplicates, dropped });
    }

    /// A journal from its frames (each the exact bytes one append wrote).
    pub fn add_journal(&mut self, file: &str, frames: &[Vec<u8>]) {
        let (mut n, mut unparsed, mut duplicates) = (0usize, 0usize, 0usize);
        for (at, frame) in frames.iter().enumerate() {
            match serde_json::from_slice::<Value>(frame) {
                Ok(v) if v.is_object() => {
                    let hash = content_hash(frame);
                    if self.push(record_of(SourceKind::Journal, file, at, hash, &v)) { n += 1 } else { duplicates += 1 }
                }
                _ => unparsed += 1,
            }
        }
        self.files.push(FileInfo { path: file.into(), kind: SourceKind::Journal, records: n, unparsed, duplicates, dropped: None });
    }

    /// Keep a record unless an earlier file already held the same bytes: a journal and its copy are one journal, and
    /// the copy is counted as duplicates, never as a second node's journal.
    fn push(&mut self, r: Record) -> bool {
        if self.by_hash.contains_key(&r.hash) {
            return false;
        }
        self.by_hash.insert(r.hash.clone(), self.records.len());
        self.records.push(r);
        true
    }

    /// The record with this hash, if any file holds it.
    pub fn get(&self, hash: &str) -> Option<&Record> {
        self.by_hash.get(hash).map(|&i| &self.records[i])
    }

    /// `mycelium explain --closure <given>` over this corpus: the argument resolved ([`resolve`](Self::resolve)), then
    /// the closure rendered. The binary calls this and nothing else, so the prefix rule is tested where it is used
    /// (#681's review, finding 5).
    pub fn closure_for(&self, given: &str, fleet: Option<usize>) -> Result<String, String> {
        self.resolve(given).map(|h| self.closure(&h, fleet))
    }

    /// The full hash a `--closure` argument names: a 64-character hash as given, or a prefix of at least
    /// [`MIN_HASH_PREFIX`] lowercase hex characters that exactly one record's hash starts with — the form
    /// [`chain`](Self::chain) prints, so a chain line can be pasted into a closure read (doc-coverage run 24, gap 1).
    /// A prefix no record has, or more than one, is refused by name.
    pub fn resolve(&self, given: &str) -> Result<String, String> {
        let hex = given.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if !hex {
            return Err(format!("{given:?} is not a lowercase hex hash or hash prefix"));
        }
        if given.len() == 64 {
            return Ok(given.to_string());
        }
        if given.len() < MIN_HASH_PREFIX || given.len() > 64 {
            return Err(format!("a hash prefix is {MIN_HASH_PREFIX} to 64 hex characters; {given:?} is {}", given.len()));
        }
        let mut found = self.records.iter().map(|r| r.hash.as_str()).filter(|h| h.starts_with(given));
        match (found.next(), found.next()) {
            (Some(h), None) => Ok(h.to_string()),
            (None, _) => Err(format!("no record in the files given has a hash starting {given}")),
            (Some(_), Some(_)) => Err(format!("{given} is the start of more than one record's hash; give more of it")),
        }
    }

    /// Journals that contributed at least one record of their own: a copy of another file is not one.
    fn journals(&self) -> usize {
        self.files.iter().filter(|f| f.kind == SourceKind::Journal && f.records > 0).count()
    }

    fn traces(&self) -> usize {
        self.files.iter().filter(|f| f.kind == SourceKind::Trace).count()
    }

    /// The nodes the records name.
    fn nodes_named(&self) -> BTreeSet<String> {
        self.records.iter().filter_map(|r| r.node.clone()).collect()
    }

    /// The rows of one run's chain, sorted: each record's index and its mark (`captured` when it carries the id,
    /// `reconstructed` when it joins by operation id **and attempt id**), how many records of those operations carry
    /// another correlation, and how many are of another attempt (ER32). [`chain`](Self::chain) and
    /// [`chain_json`](Self::chain_json) print this.
    fn chain_rows(&self, correlation: &str) -> ChainRows {
        // Captured: the record carries the id. Reconstructed: a record of the same attempt of the same operation that
        // does not. An attempt is the pair; a record naming no attempt joins only a captured one naming none.
        let captured: Vec<usize> =
            (0..self.records.len()).filter(|&i| self.records[i].correlation.as_deref() == Some(correlation)).collect();
        let ops: HashSet<&str> = captured.iter().filter_map(|&i| self.records[i].operation_id.as_deref()).collect();
        let attempts: HashSet<(&str, Option<&str>)> = captured.iter()
            .filter_map(|&i| self.records[i].operation_id.as_deref().map(|o| (o, self.records[i].attempt_id.as_deref())))
            .collect();
        let mut rows: Vec<(usize, &'static str)> = captured.iter().map(|&i| (i, "captured")).collect();
        let (mut other_correlation, mut other_attempt) = (0usize, 0usize);
        for (i, r) in self.records.iter().enumerate() {
            let Some(op) = r.operation_id.as_deref().filter(|o| ops.contains(o)) else { continue };
            match &r.correlation {
                None if attempts.contains(&(op, r.attempt_id.as_deref())) => rows.push((i, "reconstructed")),
                None => other_attempt += 1,
                Some(c) if c != correlation => other_correlation += 1,
                _ => {}
            }
        }
        self.sort_rows(&mut rows);
        ChainRows { rows, other_correlation, other_attempt }
    }

    /// Records in the files that carry no id at all — no correlation, no operation id, no parent.
    fn unattributable_records(&self) -> usize {
        self.records.iter().filter(|r| r.correlation.is_none() && r.operation_id.is_none() && r.parent.is_none()).count()
    }

    /// Every record of one run, as one chain. Each line is marked *captured*, *reconstructed* or *unattributable*.
    pub fn chain(&self, correlation: &str) -> String {
        let mut out = String::new();
        out.push_str(&format!("{SCHEMA} chain for correlation {correlation}\n"));
        self.head(&mut out);
        let ChainRows { rows, other_correlation, other_attempt } = self.chain_rows(correlation);
        if rows.is_empty() {
            out.push_str("  no record carries this correlation, and none joins to one by operation id\n");
            self.foot(&mut out);
            return out;
        }
        for (i, mark) in &rows {
            out.push_str(&self.line(&self.records[*i], mark));
            out.push('\n');
        }
        let unattributable = self.unattributable_records();
        out.push_str(&format!(
            "\n{} record(s) in the chain ({} captured, {} reconstructed by operation id); {unattributable} record(s) in the files carry no id at all and are unattributable to any run.\n",
            rows.len(),
            rows.iter().filter(|(_, m)| *m == "captured").count(),
            rows.iter().filter(|(_, m)| *m == "reconstructed").count(),
        ));
        if other_correlation > 0 {
            out.push_str(&format!("{other_correlation} record(s) of these operations carry a different correlation and are not in this chain.\n"));
        }
        if other_attempt > 0 {
            out.push_str(&format!("{other_attempt} record(s) of these operations are of another attempt (or name none beside one that does) and are not in this chain.\n"));
        }
        self.foot(&mut out);
        out
    }

    /// [`chain`](Self::chain) as one JSON document (`mycelium explain --correlation <id> --format json`,
    /// identity-and-lifecycle N3), schema [`SCHEMA`] with `"view": "chain"`: the files read, every row of the chain
    /// with its mark and the record's fields in full (hashes unshortened), and the same counts.
    pub fn chain_json(&self, correlation: &str) -> Value {
        let ChainRows { rows, other_correlation, other_attempt } = self.chain_rows(correlation);
        let records: Vec<Value> = rows.iter().map(|(i, mark)| self.record_json(&self.records[*i], mark, None)).collect();
        serde_json::json!({
            "schema": SCHEMA,
            "view": "chain",
            "correlation": correlation,
            "files": self.files_json(),
            "records": records,
            "counts": {
                "records": rows.len(),
                "captured": rows.iter().filter(|(_, m)| *m == "captured").count(),
                "reconstructed": rows.iter().filter(|(_, m)| *m == "reconstructed").count(),
                "unattributable_in_files": self.unattributable_records(),
                "other_correlation": other_correlation,
                // ER32: additive — records of these operations of another attempt, not joined.
                "other_attempt": other_attempt,
            },
            "order": ORDER_NOTE,
        })
    }

    /// The fleet line's facts: journal files given, the nodes the records name, and the distinct nodes a journal
    /// given holds records of.
    fn fleet_facts(&self) -> (usize, BTreeSet<String>, BTreeSet<String>) {
        let journal_nodes = self.records.iter().filter(|r| r.source == SourceKind::Journal).filter_map(|r| r.node.clone()).collect();
        (self.journals(), self.nodes_named(), journal_nodes)
    }

    /// Whether the closure is known complete, by distinct nodes rather than files (#767's review, M2): `Some(false)`
    /// when a node the records name has no journal here, or when fewer nodes have one than the stated fleet;
    /// `Some(true)` only when every node named has one and they number at least the stated fleet; `None` when they all
    /// have one but no fleet size was given, so the reader cannot tell.
    fn complete(nodes: &BTreeSet<String>, journal_nodes: &BTreeSet<String>, fleet: Option<usize>) -> Option<bool> {
        if !nodes.is_subset(journal_nodes) {
            return Some(false);
        }
        fleet.map(|n| journal_nodes.len() >= n)
    }

    /// Every parent cited anywhere in the files given that no file holds — the root's and the root's own parent
    /// excepted — with how many records cite it. Over all the files, not the root's tree: a hole outside the tree may
    /// be where the tree continues.
    fn holes(&self, hash: &str, root_parent: Option<&String>) -> BTreeMap<String, usize> {
        let mut holes: BTreeMap<String, usize> = BTreeMap::new();
        for r in &self.records {
            if let Some(p) = &r.parent && self.get(p).is_none() && p != hash && Some(p) != root_parent {
                *holes.entry(p.clone()).or_default() += 1;
            }
        }
        holes
    }

    /// The dependency closure of one record: it, and every record whose parent chain reaches it, across the files
    /// given. Holes are named and never filled; a federation edge is a boundary; each record is visited once.
    pub fn closure(&self, hash: &str, fleet: Option<usize>) -> String {
        let mut out = String::new();
        out.push_str(&format!("{SCHEMA} closure of {hash}\n"));
        self.head(&mut out);
        let (journals, nodes, journal_nodes) = self.fleet_facts();
        // By distinct nodes, as the JSON form's `complete` (#767's confirm round, 2): two journals of one node are one
        // node's, and a node named with no journal here is a journal missing whatever the files number.
        let uncovered: Vec<String> = nodes.difference(&journal_nodes).cloned().collect();
        const NOT_HERE: &str = "a record on a node whose journal is not here is not in this closure";
        let fleet_line = match fleet {
            Some(n) if journals < n => format!("INCOMPLETE: {journals} journal(s) given for a fleet of {n} nodes — a record on a node whose journal is not here is not in this closure.\n"),
            Some(n) if journal_nodes.len() < n => format!("INCOMPLETE: {journals} journal(s) given, from {} node(s), for a fleet of {n} nodes — {NOT_HERE}.\n", journal_nodes.len()),
            Some(n) if !uncovered.is_empty() => format!("INCOMPLETE: {journals} journal(s) given for a fleet of {n} nodes, and the records name {} node(s) with no journal here ({}) — {NOT_HERE}.\n", uncovered.len(), uncovered.join(", ")),
            Some(n) => format!("{journals} journal(s) given for a fleet of {n} nodes.\n"),
            None if journals >= nodes.len() && !uncovered.is_empty() => format!("INCOMPLETE: {journals} journal(s) given, and the records name {} node(s) with no journal here ({}) — {NOT_HERE}. Pass --fleet <n> to state the fleet's size.\n", uncovered.len(), uncovered.join(", ")),
            None if journals < nodes.len() => format!("INCOMPLETE: {journals} journal(s) given, and the records name {} node(s) ({}) — a record on a node whose journal is not here is not in this closure. Pass --fleet <n> to state the fleet's size.\n", nodes.len(), nodes.iter().cloned().collect::<Vec<_>>().join(", ")),
            None => format!("{journals} journal(s) given; the records name {} node(s). The fleet's size is not known to this reader: pass --fleet <n>, or a closure over fewer journals than nodes is incomplete without saying so.\n", nodes.len()),
        };
        out.push_str(&fleet_line);

        let Some(root) = self.get(hash) else {
            out.push_str(&format!("  the root {hash} is in none of the files given — "));
            out.push_str(&self.hole_reason());
            out.push('\n');
            self.cited_by(hash, &mut out);
            self.foot(&mut out);
            return out;
        };
        let order = self.visit(hash);
        let boundaries = order.iter().filter(|(_, i)| self.records[*i].enforcement_point.as_deref() == Some(FEDERATION_EDGE)).count();
        let root_parent = root.parent.clone();
        for (depth, i) in &order {
            let r = &self.records[*i];
            let mark = if *depth == 0 { if root_parent.is_some() { "captured" } else { "captured, a root" } } else { "captured" };
            out.push_str(&format!("{}{}", "  ".repeat(*depth), self.line(r, mark)));
            if r.enforcement_point.as_deref() == Some(FEDERATION_EDGE) {
                out.push_str("  [boundary: a federation edge — the partner's journals are private; this is the leaf, not the end of the chain]");
            }
            out.push('\n');
        }
        if let Some(p) = &root_parent && self.get(p).is_none() {
            out.push_str(&format!("  the root's own parent {p} is in none of the files given — "));
            out.push_str(&self.hole_reason());
            out.push('\n');
        }
        let holes = self.holes(hash, root_parent.as_ref());
        out.push_str(&format!(
            "\n{} record(s) in the closure over {} file(s); {boundaries} federation boundary(ies); {} hole(s) cited elsewhere in these files.\n",
            order.len(),
            self.files.len(),
            holes.len()
        ));
        for (p, n) in &holes {
            out.push_str(&format!("  hole: {p} is cited by {n} record(s) and is in none of the files given — {}\n", self.hole_reason()));
        }
        self.foot(&mut out);
        out
    }

    /// `mycelium explain --closure <given> --format json`: the argument resolved as [`closure_for`](Self::closure_for)
    /// resolves it, then [`closure_json`](Self::closure_json).
    pub fn closure_json_for(&self, given: &str, fleet: Option<usize>) -> Result<Value, String> {
        self.resolve(given).map(|h| self.closure_json(&h, fleet))
    }

    /// [`closure`](Self::closure) as one JSON document (identity-and-lifecycle N3), schema [`SCHEMA`] with
    /// `"view": "closure"`: the files read; the fleet facts (`journal_nodes`, the distinct nodes a journal given holds
    /// records of; `complete` is `false` unless every node named is one of them, and they number at least the stated
    /// fleet — `true` — or no fleet size was given — `null`, the reader cannot tell); the members in render
    /// order, each with its depth and whether it is a federation boundary; the root's missing parent and every other
    /// hole, with what a hole may be; and the counts. A root in none of the files is `"root_found": false` with no
    /// members, as the text says.
    pub fn closure_json(&self, hash: &str, fleet: Option<usize>) -> Value {
        use serde_json::json;
        let (journals, nodes, journal_nodes) = self.fleet_facts();
        let complete = Self::complete(&nodes, &journal_nodes, fleet);
        let fleet_v = json!({ "journals": journals, "fleet": fleet, "nodes_named": nodes, "journal_nodes": journal_nodes, "complete": complete });
        let root = self.get(hash);
        let order = if root.is_some() { self.visit(hash) } else { Vec::new() };
        let root_parent = root.and_then(|r| r.parent.clone());
        let members: Vec<Value> = order
            .iter()
            .map(|(depth, i)| {
                let r = &self.records[*i];
                let mark = if *depth == 0 && root_parent.is_none() { "captured, a root" } else { "captured" };
                self.record_json(r, mark, Some(*depth))
            })
            .collect();
        let boundaries = order.iter().filter(|(_, i)| self.records[*i].enforcement_point.as_deref() == Some(FEDERATION_EDGE)).count();
        let holes = if root.is_some() { self.holes(hash, root_parent.as_ref()) } else { BTreeMap::new() };
        let root_parent_missing = root_parent.as_ref().filter(|p| self.get(p).is_none());
        json!({
            "schema": SCHEMA,
            "view": "closure",
            "root": hash,
            "root_found": root.is_some(),
            "root_cited_by": if root.is_none() { self.records.iter().filter(|r| r.parent.as_deref() == Some(hash)).count() } else { 0 },
            "root_parent_missing": root_parent_missing,
            "files": self.files_json(),
            "fleet": fleet_v,
            "records": members,
            "holes": holes.iter().map(|(p, n)| json!({ "hash": p, "cited_by": n })).collect::<Vec<_>>(),
            "hole_reason": self.hole_reason(),
            "counts": { "records": order.len(), "files": self.files.len(), "boundaries": boundaries, "holes": holes.len() },
            "order": ORDER_NOTE,
        })
    }

    /// The files read, for a JSON document: each one's path as given, kind, records, unparsed lines, duplicates of an
    /// earlier file's records, and the sink's drop counters beside a trace (`null` when not given, which is not zero).
    fn files_json(&self) -> Value {
        Value::Array(
            self.files
                .iter()
                .map(|f| {
                    serde_json::json!({
                        "path": f.path, "kind": f.kind.word(), "records": f.records, "unparsed": f.unparsed,
                        "duplicates": f.duplicates, "dropped": f.dropped,
                    })
                })
                .collect(),
        )
    }

    /// One record for a JSON document: what [`line`](Self::line) prints, every field whole — the full hash, the full
    /// parent and whether a file holds it — and `depth` in a closure.
    fn record_json(&self, r: &Record, mark: &str, depth: Option<usize>) -> Value {
        let mut v = serde_json::json!({
            "mark": mark,
            "source": r.source.word(),
            "file": r.file,
            "index": r.index,
            "hash": r.hash,
            "kind": r.kind,
            "at_ms": r.at_ms,
            "node": r.node,
            "enforcement_point": r.enforcement_point,
            "correlation": r.correlation,
            "operation_id": r.operation_id,
            "attempt_id": r.attempt_id,
            "parent": r.parent,
            "parent_held": r.parent.as_ref().map(|p| self.get(p).is_some()),
            "summary": r.summary,
        });
        if let Some(d) = depth {
            v["depth"] = serde_json::json!(d);
            v["boundary"] = serde_json::json!(r.enforcement_point.as_deref() == Some(FEDERATION_EDGE));
        }
        v
    }

    /// The closure's members in render order, as `(depth, index)`: the root, then breadth-first every record whose
    /// `parent` names a member, each once; a federation edge is not expanded.
    fn visit(&self, hash: &str) -> Vec<(usize, usize)> {
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, r) in self.records.iter().enumerate() {
            if let Some(p) = &r.parent {
                children.entry(p.as_str()).or_default().push(i);
            }
        }
        let mut seen: HashSet<String> = HashSet::new();
        let mut order: Vec<(usize, usize)> = Vec::new();
        let mut queue: VecDeque<(usize, usize)> = VecDeque::new();
        let Some(&root_i) = self.by_hash.get(hash) else { return order };
        seen.insert(hash.to_string());
        queue.push_back((0, root_i));
        while let Some((depth, i)) = queue.pop_front() {
            order.push((depth, i));
            let r = &self.records[i];
            if r.enforcement_point.as_deref() == Some(FEDERATION_EDGE) {
                continue;
            }
            if let Some(kids) = children.get(r.hash.as_str()) {
                let mut kids = kids.clone();
                self.sort_indices(&mut kids);
                for k in kids {
                    if seen.insert(self.records[k].hash.clone()) {
                        queue.push_back((depth + 1, k));
                    }
                }
            }
        }
        order
    }

    /// The hashes of a closure's members, the root first — what [`closure`](Self::closure) renders, for a caller
    /// that wants the set rather than the text (the fuzz hook asserts each appears once).
    pub fn closure_members(&self, hash: &str) -> Vec<String> {
        self.visit(hash).into_iter().map(|(_, i)| self.records[i].hash.clone()).collect()
    }

    fn cited_by(&self, hash: &str, out: &mut String) {
        let n = self.records.iter().filter(|r| r.parent.as_deref() == Some(hash)).count();
        if n > 0 {
            out.push_str(&format!("  {n} record(s) cite it as their parent.\n"));
        }
    }

    /// What a hole may be — stated, never resolved.
    fn hole_reason(&self) -> String {
        let drops: u64 = self.files.iter().filter_map(|f| f.dropped.as_ref()).map(|d| d.values().sum::<u64>()).sum();
        let traces = self.traces();
        let mut s = String::from("a journal not given, a record pruned by retention or crypto-shredded");
        if traces > 0 {
            s.push_str(&format!(", or a decision the sink dropped (the {traces} trace(s) given report {drops} dropped record(s)"));
            if self.files.iter().any(|f| f.kind == SourceKind::Trace && f.dropped.is_none()) {
                s.push_str("; a trace without decisions.stats.json beside it reports none, which is not zero");
            }
            s.push(')');
        }
        s
    }

    fn head(&self, out: &mut String) {
        for f in &self.files {
            let d = match &f.dropped {
                Some(d) => format!("; sink dropped {}", d.values().sum::<u64>()),
                None if f.kind == SourceKind::Trace => "; sink counters not given".to_string(),
                None => String::new(),
            };
            let dup = if f.duplicates > 0 { format!(", {} duplicate(s) of an earlier file's records", f.duplicates) } else { String::new() };
            out.push_str(&format!("  {}: {} record(s), {} unparsed{dup}{d} ({})\n", f.kind.word(), f.records, f.unparsed, f.path));
        }
    }

    fn foot(&self, out: &mut String) {
        out.push_str(&format!("Order: {ORDER_NOTE}\n"));
    }

    fn sort_rows(&self, rows: &mut [(usize, &'static str)]) {
        rows.sort_by_key(|(i, _)| self.order_key(*i));
    }

    fn sort_indices(&self, idx: &mut [usize]) {
        idx.sort_by_key(|i| self.order_key(*i));
    }

    /// Event time first (a record without one sorts after those with one, by file order).
    fn order_key(&self, i: usize) -> (u8, u64, usize, usize) {
        let r = &self.records[i];
        let file_pos = self.files.iter().position(|f| f.path == r.file).unwrap_or(0);
        match r.at_ms {
            Some(t) => (0, t, file_pos, r.index),
            None => (1, 0, file_pos, r.index),
        }
    }

    fn line(&self, r: &Record, mark: &str) -> String {
        let at = r.at_ms.map(|t| format!("t={t}")).unwrap_or_else(|| "t=-".into());
        let short = &r.hash[..12.min(r.hash.len())];
        let parent = match &r.parent {
            Some(p) => format!(" parent={}{}", &p[..12.min(p.len())], if self.get(p).is_some() { "" } else { " (hole)" }),
            None => String::new(),
        };
        let corr = r.correlation.as_deref().map(|c| format!(" correlation={c}")).unwrap_or_default();
        let op = r.operation_id.as_deref().map(|o| format!(" op={o}")).unwrap_or_default();
        let node = r.node.as_deref().map(|n| format!(" @{n}")).unwrap_or_default();
        let point = r.enforcement_point.as_deref().map(|p| format!(" point={p}")).unwrap_or_default();
        format!("[{mark}] {} {} {short} {at}{node}{point}{corr}{op}{parent} — {}", r.source.word(), r.kind, r.summary)
    }
}

/// The longest trace line [`find_in_trace`] reads — the decision sink's default byte bound, which no one record exceeds
/// (a record larger than the sink's bound is dropped `Oversized`). A longer line is skipped and counted.
pub const MAX_TRACE_LINE_BYTES: usize = 1 << 20;

/// What [`find_in_trace`] read from a written trace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraceLookup {
    /// Whether the file exists. A missing file is **not** an empty trace: it may not have been written yet.
    pub exists: bool,
    /// The line whose content hash is the one asked for, without its newline — the bytes the hash is over.
    pub line: Option<String>,
    /// The records read before it was found, or in the whole file: lines that parse as a JSON object, as
    /// [`Corpus::add_trace`] counts them.
    pub records: usize,
    /// Lines that are not a record — not UTF-8, not a JSON object — skipped, as `add_trace` skips them.
    pub unparsed: usize,
    /// Lines longer than [`MAX_TRACE_LINE_BYTES`], skipped unread.
    pub oversized: usize,
}

/// One record of a written decision trace by its content hash, read a line at a time and each line bounded — the rule
/// [`Corpus::add_trace`] hashes and counts by (a line without its newline or `\r\n`, a record only if it parses as a
/// JSON object), so a hash `mycelium explain --closure` resolves is one this finds. For the by-hash read route
/// (adopter-surface Y4), which serves from the trace a node's embedder declares it writes.
pub fn find_in_trace(path: &Path, hash: &str) -> std::io::Result<TraceLookup> {
    use std::io::BufRead;
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(TraceLookup::default()),
        Err(e) => return Err(e),
    };
    let mut out = TraceLookup { exists: true, ..TraceLookup::default() };
    let mut reader = std::io::BufReader::new(file);
    let mut line: Vec<u8> = Vec::new();
    let mut too_long = false;
    loop {
        let buf = reader.fill_buf()?;
        let at_end = buf.is_empty();
        let (chunk, newline) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (&buf[..i], true),
            None => (buf, false),
        };
        let ends_line = newline || at_end;
        if !too_long {
            if line.len() + chunk.len() > MAX_TRACE_LINE_BYTES {
                too_long = true;
                line.clear();
            } else {
                line.extend_from_slice(chunk);
            }
        }
        let used = chunk.len() + usize::from(ends_line && !at_end);
        reader.consume(used);
        if ends_line {
            if too_long {
                out.oversized += 1;
            } else if let Some(found) = trace_line(&mut out, &mut line, newline, hash) {
                out.line = Some(found);
                return Ok(out);
            }
            line.clear();
            too_long = false;
        }
        if at_end {
            return Ok(out);
        }
    }
}

/// One whole line of a trace: counted as a record or as unparsed, and returned when it is the record asked for. A `\r`
/// is part of the line ending only before a `\n`, as [`str::lines`] reads it: a last line's bare `\r` is kept.
fn trace_line(out: &mut TraceLookup, line: &mut Vec<u8>, newline: bool, hash: &str) -> Option<String> {
    if newline && line.last() == Some(&b'\r') {
        line.pop();
    }
    let Ok(text) = std::str::from_utf8(line) else {
        out.unparsed += 1;
        return None;
    };
    if text.trim().is_empty() {
        return None;
    }
    if !serde_json::from_str::<Value>(text).is_ok_and(|v| v.is_object()) {
        out.unparsed += 1;
        return None;
    }
    if content_hash(text.as_bytes()) == hash {
        return Some(text.to_string());
    }
    out.records += 1;
    None
}

/// A journal begins with its marker. One that 2.x wrote begins with a little-endian length that fits the file and a JSON object of that length:
/// taken for a journal too, so that reading it says what it is. Tried first — a text file is read as a journal only if it is one, so a
/// trace line that happens to spell a length cannot pass (an empty file is neither; it reads as an empty trace).
fn looks_like_journal(bytes: &[u8]) -> bool {
    if crate::agent::journal::begins_as_one(bytes) {
        return true;
    }
    if bytes.len() < 4 {
        return false;
    }
    let len = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    len > 0 && bytes.len() >= 4 + len && serde_json::from_slice::<Value>(&bytes[4..4 + len]).is_ok_and(|v| v.is_object())
}

/// `decisions.stats.json` beside a trace **named `decisions.jsonl`** (the stem's and the bundle's convention) — a
/// trace under another name in a shared directory is given no counters rather than another trace's.
fn sibling_stats(trace: &Path) -> Option<BTreeMap<String, u64>> {
    if trace.file_name()?.to_str()? != "decisions.jsonl" {
        return None;
    }
    let p = trace.parent()?.join("decisions.stats.json");
    let v: Value = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
    let mut m = BTreeMap::new();
    for (k, x) in v.as_object()? {
        if k.starts_with("dropped_") && let Some(n) = x.as_u64() {
            m.insert(k.clone(), n);
        }
    }
    Some(m)
}

fn str_of(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_owned)
}

/// One record from its JSON, whichever schema wrote it.
fn record_of(source: SourceKind, file: &str, index: usize, hash: String, v: &Value) -> Record {
    let schema = str_of(v, "schema").unwrap_or_default();
    // `mycelium.ae/evidence/1` is what `AeEvidence` writes; a record with an enforcement point is one regardless.
    let evidence = schema.starts_with("mycelium.ae/evidence") || v.get("enforcement_point").is_some();
    let (kind, node, summary, enforcement_point) = if evidence {
        let kind = str_of(v, "kind").unwrap_or_else(|| "decided".into());
        let decision = v.get("decision").map(|d| d.as_str().map(str::to_owned).unwrap_or_else(|| d.to_string())).unwrap_or_default();
        let execution = v.get("execution").map(|e| e.as_str().map(str::to_owned).unwrap_or_else(|| e.to_string())).unwrap_or_default();
        let summary = format!(
            "{} {} {} → {decision}, execution {execution}, policy {}",
            str_of(v, "subject").unwrap_or_default(),
            str_of(v, "operation").unwrap_or_default(),
            str_of(v, "resource").unwrap_or_default(),
            str_of(v, "policy_revision").unwrap_or_default()
        );
        (kind, str_of(v, "node"), summary, str_of(v, "enforcement_point"))
    } else {
        let rule = str_of(v, "rule").unwrap_or_else(|| "?".into());
        let summary = format!(
            "{} → {} {}{}",
            str_of(v, "trigger").unwrap_or_default(),
            v.get("outcome").map(|o| o.as_str().map(str::to_owned).unwrap_or_else(|| o.to_string())).unwrap_or_default(),
            str_of(v, "reason").unwrap_or_default(),
            str_of(v, "effect").map(|e| format!(" ⇒ {e}")).unwrap_or_default()
        );
        (rule, str_of(v, "node"), summary, None)
    };
    Record {
        source,
        file: file.into(),
        index,
        hash,
        duplicate: false,
        kind,
        correlation: str_of(v, "correlation"),
        parent: str_of(v, "parent"),
        operation_id: str_of(v, "operation_id"),
        attempt_id: str_of(v, "attempt_id"),
        at_ms: v.get("at_ms").and_then(Value::as_u64),
        node,
        enforcement_point,
        summary,
    }
}

/// The fuzz hook (§12.6's registry): a trace's text parsed as a corpus, then every record's chain and closure
/// rendered. The invariant: rendering terminates, prints its own root, and visits each record at most once, whatever
/// a hostile file puts in `parent`. `true` when at least one record parsed, so the seed's reachability can be asserted.
#[cfg(feature = "fuzz-internals")]
pub fn fuzz_corpus_render(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else { return false };
    let mut c = Corpus::default();
    c.add_trace("fuzz", text, None);
    for r in c.records.clone() {
        let members = c.closure_members(&r.hash);
        assert_eq!(members.first(), Some(&r.hash), "a closure begins with its root");
        let distinct: HashSet<&String> = members.iter().collect();
        assert_eq!(distinct.len(), members.len(), "a closure visits each record once");
        let out = c.closure(&r.hash, None);
        let rendered = out.lines().filter(|l| l.trim_start().starts_with("[captured")).count();
        assert_eq!(rendered, members.len(), "every member is rendered once, and nothing else is");
        if let Some(id) = &r.correlation {
            let _ = c.chain(id);
        }
    }
    !c.records.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn evidence(at: u64, op: &str, kind: &str, correlation: Option<&str>, parent: Option<&str>, point: &str) -> String {
        // The shape `AeEvidence` writes (`mycelium.ae/evidence/1`, `node`); `a_real_evidence_record_is_attributed_to_its_node`
        // below holds this helper to the product's own serialisation.
        let mut v = json!({
            "schema": "mycelium.ae/evidence/1", "kind": kind, "at_ms": at, "subject": "oidc:idp/alice", "operation": "tools/call",
            "resource": "tool:post@n1", "decision": "permit", "execution": "attempted", "policy_revision": "rev-1",
            "enforcement_point": point, "operation_id": op, "attempt_id": format!("{op}/1"), "node": "127.0.0.1:7001"
        });
        if let Some(c) = correlation { v["correlation"] = json!(c); }
        if let Some(p) = parent { v["parent"] = json!(p); }
        v.to_string()
    }

    fn decision(seq: u64, correlation: Option<&str>, parent: Option<&str>) -> String {
        let mut v = json!({"schema": "mycelium.decision/1", "rule": "signal.admission", "rule_revision": 2, "node": "127.0.0.1:7002",
            "seq": seq, "trigger": "frame", "outcome": "Permitted", "reason": "under_fill"});
        if let Some(c) = correlation { v["correlation"] = json!(c); }
        if let Some(p) = parent { v["parent"] = json!(p); }
        v.to_string()
    }

    /// A chain across a journal and a trace: captured records carry the id, the execution record of a captured
    /// decision is reconstructed by operation id, and a record with no id is unattributable.
    #[test]
    fn a_chain_marks_captured_reconstructed_and_unattributable() {
        let mut c = Corpus::default();
        let decided = evidence(10, "op-1", "decided", Some("run-7"), None, "gateway:mcp/tools/call");
        let executed = evidence(10, "op-1", "execution", None, None, "gateway:mcp/tools/call");
        let stranger = json!({"schema": "mycelium.ae/evidence/1", "kind": "decided", "subject": "x", "enforcement_point": "p"}).to_string();
        c.add_journal("a.log", &[decided.clone().into_bytes(), executed.into_bytes(), stranger.into_bytes()]);
        let h = content_hash(decided.as_bytes());
        c.add_trace("d.jsonl", &format!("{}\n{}\n", decision(1, Some("run-7"), Some(&h)), decision(2, None, None)), None);
        let out = c.chain("run-7");
        assert!(out.contains("[captured] journal decided"), "{out}");
        assert!(out.contains("[reconstructed] journal execution"), "{out}");
        assert!(out.contains("[captured] trace signal.admission"), "{out}");
        assert!(out.contains("3 record(s) in the chain (2 captured, 1 reconstructed by operation id); 2 record(s) in the files carry no id at all"), "{out}");
        assert!(c.chain("run-8").contains("no record carries this correlation"));
    }

    /// ER32 (R7-02): a record of the same operation but **another attempt** is not reconstructed into the chain —
    /// the module's "same attempt" — and is counted beside it. Before the fix the join read `operation_id` alone, so
    /// a retry's execution record joined the first attempt's correlation.
    #[test]
    fn a_record_of_another_attempt_of_the_operation_is_not_reconstructed() {
        let mut c = Corpus::default();
        let decided = evidence(10, "op-1", "decided", Some("run-7"), None, "gateway:mcp/tools/call");
        let executed = evidence(11, "op-1", "execution", None, None, "gateway:mcp/tools/call");
        let mut retry: Value = serde_json::from_str(&evidence(12, "op-1", "execution", None, None, "gateway:mcp/tools/call")).unwrap();
        retry["attempt_id"] = json!("op-1/2");
        c.add_journal("a.log", &[decided.into_bytes(), executed.into_bytes(), retry.to_string().into_bytes()]);
        let out = c.chain("run-7");
        assert!(out.contains("2 record(s) in the chain (1 captured, 1 reconstructed by operation id)"), "{out}");
        assert!(out.contains("1 record(s) of these operations are of another attempt"), "{out}");
        let j = c.chain_json("run-7");
        assert_eq!(j["counts"]["records"], 2, "{j}");
        assert_eq!(j["counts"]["other_attempt"], 1, "an additive count: {j}");
    }

    /// ER32 (R7-08): a record's `index` is its position in the file — a line of a trace, a frame of a journal —
    /// whatever was skipped before it. Before the fix it counted accepted records, so one unparsed line (or a
    /// duplicate) shifted every later index by one.
    #[test]
    fn a_records_index_is_its_position_in_the_file() {
        let mut c = Corpus::default();
        c.add_trace("d.jsonl", &format!("not json\n{}\n{}\n", decision(1, Some("r"), None), decision(2, Some("r"), None)), None);
        let idx: Vec<usize> = c.records.iter().map(|r| r.index).collect();
        assert_eq!(idx, [1, 2], "the line each record is on, from 0");
        let ok = evidence(10, "op-1", "decided", Some("r"), None, "p");
        c.add_journal("a.log", &[b"garbage".to_vec(), ok.into_bytes()]);
        assert_eq!(c.records.last().map(|r| r.index), Some(1), "the frame it is, from 0");
    }

    /// A closure names every dependent record and no independent one; a hole is named with the sink's counters;
    /// a federation edge is a boundary; a cycle terminates.
    #[test]
    fn a_closure_follows_parents_names_holes_and_stops_at_a_federation_edge() {
        let mut c = Corpus::default();
        let root = evidence(1, "op-r", "decided", Some("run-1"), None, "gateway:mcp/tools/call");
        let rh = content_hash(root.as_bytes());
        let child = evidence(2, "op-c", "decided", Some("run-1"), Some(&rh), "provider");
        let ch = content_hash(child.as_bytes());
        let grandchild = decision(5, Some("run-1"), Some(&ch));
        let independent = evidence(3, "op-i", "decided", Some("run-2"), None, "gateway:mcp/tools/call");
        let edge = evidence(4, "op-e", "decided", Some("run-1"), Some(&rh), FEDERATION_EDGE);
        let eh = content_hash(edge.as_bytes());
        let beyond = evidence(6, "op-b", "decided", Some("run-1"), Some(&eh), "gateway:a2a");
        let orphan = evidence(7, "op-o", "decided", Some("run-1"), Some(&"f".repeat(64)), "provider");
        c.add_journal("n1.log", &[root.into_bytes(), child.into_bytes(), independent.into_bytes(), edge.into_bytes(), beyond.into_bytes(), orphan.into_bytes()]);
        let mut dropped = BTreeMap::new();
        dropped.insert("dropped_full".to_string(), 3u64);
        c.add_trace("d.jsonl", &format!("{grandchild}\n"), Some(dropped));
        let out = c.closure(&rh, Some(3));
        assert!(out.contains("INCOMPLETE: 1 journal(s) given for a fleet of 3 nodes"), "{out}");
        assert!(out.contains("[captured, a root] journal decided"), "{out}");
        assert!(out.contains("  [captured] journal decided") && out.contains("    [captured] trace signal.admission"), "{out}");
        assert!(out.contains("[boundary: a federation edge"), "{out}");
        assert!(!out.contains("op=op-b"), "a record beyond the edge is not reached through it: {out}");
        assert!(!out.contains("op=op-i"), "an independent record is not in the closure: {out}");
        assert!(out.contains("4 record(s) in the closure"), "{out}");
        assert!(out.contains(&format!("hole: {} is cited by 1 record(s)", "f".repeat(64))), "{out}");
        assert!(out.contains("report 3 dropped record(s)"), "{out}");
        // A root whose own parent is in no file says so; a hostile parent that is not a hash at all is a hole like any
        // other (a cycle cannot arise from content hashes — a record cannot contain the hash of a record that contains
        // its own — so the visited set guards only a repeated child).
        let mut h = Corpus::default();
        let a = decision(1, None, Some("not-even-a-hash"));
        h.add_trace("hostile.jsonl", &format!("{a}\n"), None);
        let out = h.closure(&content_hash(a.as_bytes()), None);
        assert!(out.contains("1 record(s) in the closure"), "{out}");
        assert!(out.contains("the root's own parent not-even-a-hash is in none of the files given"), "{out}");
    }

    /// The JSON forms (identity-and-lifecycle N3) carry what the text does: the chain's rows with their marks and full
    /// hashes, and its counts; the closure's members with depth and boundary, its holes, its fleet facts — `complete`
    /// `false` where the text says INCOMPLETE — and a root in none of the files as `root_found: false`.
    #[test]
    fn the_json_chain_and_closure_say_what_the_text_says() {
        let mut c = Corpus::default();
        let root = evidence(1, "op-r", "decided", Some("run-1"), None, "gateway:mcp/tools/call");
        let rh = content_hash(root.as_bytes());
        let executed = evidence(1, "op-r", "execution", None, None, "gateway:mcp/tools/call");
        let edge = evidence(4, "op-e", "decided", Some("run-1"), Some(&rh), FEDERATION_EDGE);
        let orphan = evidence(7, "op-o", "decided", Some("run-1"), Some(&"f".repeat(64)), "provider");
        c.add_journal("n1.log", &[root.into_bytes(), executed.into_bytes(), edge.into_bytes(), orphan.into_bytes()]);
        c.add_trace("d.jsonl", &format!("{}\n", decision(1, None, None)), None);

        let chain = c.chain_json("run-1");
        assert_eq!((chain["schema"].as_str(), chain["view"].as_str()), (Some(SCHEMA), Some("chain")));
        let marks: Vec<&str> = chain["records"].as_array().unwrap().iter().map(|r| r["mark"].as_str().unwrap()).collect();
        assert_eq!(marks, ["captured", "reconstructed", "captured", "captured"], "{chain:#}");
        assert_eq!(chain["records"][0]["hash"], rh, "the full hash, not the text's prefix");
        assert_eq!(chain["counts"], json!({ "records": 4, "captured": 3, "reconstructed": 1, "unattributable_in_files": 1, "other_correlation": 0, "other_attempt": 0 }));
        assert_eq!(chain["files"][1], json!({ "path": "d.jsonl", "kind": "trace", "records": 1, "unparsed": 0, "duplicates": 0, "dropped": null }));
        assert!(c.chain_json("run-9")["records"].as_array().unwrap().is_empty());

        let closure = c.closure_json(&rh, Some(3));
        assert_eq!((closure["view"].as_str(), closure["root_found"].as_bool()), (Some("closure"), Some(true)));
        assert_eq!(closure["fleet"], json!({ "journals": 1, "fleet": 3, "nodes_named": ["127.0.0.1:7001", "127.0.0.1:7002"],
            "journal_nodes": ["127.0.0.1:7001"], "complete": false }));
        let members = closure["records"].as_array().unwrap();
        assert_eq!(members.len(), 2, "{closure:#}");
        assert_eq!((members[0]["mark"].as_str(), members[0]["depth"].as_u64()), (Some("captured, a root"), Some(0)));
        assert_eq!((members[1]["depth"].as_u64(), members[1]["boundary"].as_bool()), (Some(1), Some(true)));
        assert_eq!(members[1]["parent_held"], true);
        assert_eq!(closure["holes"], json!([{ "hash": "f".repeat(64), "cited_by": 1 }]));
        assert_eq!(closure["counts"], json!({ "records": 2, "files": 2, "boundaries": 1, "holes": 1 }));
        // A fleet of one stated, but the trace names a second node with no journal here: not complete (#767's review,
        // M2 — this line pinned `true` beside `nodes_named` listing two nodes).
        assert_eq!(c.closure_json(&rh, Some(1))["fleet"]["complete"], false);
        assert_eq!(c.closure_json(&rh, None)["fleet"]["complete"], false, "a node named without a journal");

        let missing = c.closure_json(&"0".repeat(64), None);
        assert_eq!((missing["root_found"].as_bool(), missing["records"].as_array().map(Vec::len)), (Some(false), Some(0)));
        assert_eq!(c.closure_json_for(&rh[..12], None).unwrap(), c.closure_json(&rh, None), "the prefix rule, as the text's");
        assert!(c.closure_json_for("0123", None).is_err());
    }

    /// `complete` counts nodes, not files (#767's review, M2): two journals from one node are one node's, so a fleet of
    /// two is not complete with them; every node named with a journal, and as many as the stated fleet, is.
    #[test]
    fn complete_counts_distinct_nodes_not_journal_files() {
        let one = evidence(1, "op-1", "decided", None, None, "gateway:mcp/tools/call");
        let rh = content_hash(one.as_bytes());
        let two = evidence(2, "op-2", "decided", None, Some(&rh), "provider");
        let mut c = Corpus::default();
        c.add_journal("n1-a.log", &[one.clone().into_bytes()]);
        c.add_journal("n1-b.log", &[two.clone().into_bytes()]);
        let f = &c.closure_json(&rh, Some(2))["fleet"];
        assert_eq!((f["journals"].as_u64(), f["journal_nodes"].as_array().map(Vec::len)), (Some(2), Some(1)), "{f}");
        assert_eq!(f["complete"], false, "two files, one node, a fleet of two: {f}");
        // The text form says the same (#767's confirm round, 2): it counted files, and printed no INCOMPLETE here.
        let text = c.closure(&rh, Some(2));
        assert!(text.contains("INCOMPLETE: 2 journal(s) given, from 1 node(s), for a fleet of 2 nodes"), "{text}");
        assert!(c.closure(&rh, Some(1)).contains("\n2 journal(s) given for a fleet of 1 nodes.\n"), "complete: no INCOMPLETE");
        // A trace naming a node with no journal here, whatever the files number.
        let mut t = c.clone();
        t.add_trace("d.jsonl", &format!("{}\n", decision(1, None, None)), None);
        assert!(t.closure(&rh, Some(1)).contains("with no journal here (127.0.0.1:7002)"), "{}", t.closure(&rh, Some(1)));
        assert!(t.closure(&rh, None).contains("INCOMPLETE: 2 journal(s) given, and the records name 1 node(s) with no journal here (127.0.0.1:7002)"), "{}", t.closure(&rh, None));
        assert_eq!(t.closure_json(&rh, Some(1))["fleet"]["complete"], false);
        assert_eq!(c.closure_json(&rh, Some(1))["fleet"]["complete"], true, "every node named has a journal, and the fleet is one");
        assert!(c.closure_json(&rh, None)["fleet"]["complete"].is_null(), "all named nodes covered, the fleet's size unknown");
        // The second node's journal, named in a record, makes a fleet of two complete.
        let other = json!({"schema": "mycelium.ae/evidence/1", "kind": "decided", "at_ms": 3, "subject": "s", "enforcement_point": "provider",
            "operation_id": "op-3", "node": "127.0.0.1:7009", "parent": rh}).to_string();
        c.add_journal("n9.log", &[other.into_bytes()]);
        assert_eq!(c.closure_json(&rh, Some(2))["fleet"]["complete"], true);
        assert_eq!(c.closure_json(&rh, Some(3))["fleet"]["complete"], false, "fewer nodes than the stated fleet");
    }

    /// A closure read takes the prefix a chain prints: a unique prefix resolves to its record's full hash; one no
    /// record has, one several share, one too short or not hex are refused by name; a full hash passes as given
    /// (doc-coverage run 24, gap 1 — `--correlation` printed 12 characters that `--closure` refused).
    #[test]
    fn a_closure_read_takes_the_prefix_a_chain_prints() {
        let mut c = Corpus::default();
        let one = evidence(1, "op-1", "decided", Some("run-1"), None, "gateway:mcp/tools/call");
        let two = evidence(2, "op-2", "decided", Some("run-1"), None, "provider");
        let (h1, h2) = (content_hash(one.as_bytes()), content_hash(two.as_bytes()));
        c.add_journal("a.log", &[one.into_bytes(), two.into_bytes()]);
        let printed = &h1[..12];
        assert!(c.chain("run-1").contains(printed), "the chain prints the 12-character prefix");
        assert_eq!(c.resolve(printed).as_deref(), Ok(h1.as_str()), "the printed prefix resolves");
        assert_eq!(c.resolve(&h2).as_deref(), Ok(h2.as_str()), "a full hash passes as given");
        assert!(c.resolve("0123").unwrap_err().contains("8 to 64"), "too short");
        assert!(c.resolve("ABCDEF0123").unwrap_err().contains("lowercase hex"), "not hex");
        let none = if h1.starts_with('0') || h2.starts_with('0') { "ffffffffffff" } else { "000000000000" };
        assert!(c.resolve(none).unwrap_err().contains("no record"), "no record has it");
        // Two hashes sharing their first eight characters are vanishingly rare; the shared prefix is "" here only
        // when built by hand, so ambiguity is shown on a corpus whose records share a prefix by construction.
        let mut d = Corpus::default();
        d.records = vec![Record { hash: format!("abcdef01{}", "0".repeat(56)), ..c.records[0].clone() }, Record { hash: format!("abcdef01{}", "1".repeat(56)), ..c.records[1].clone() }];
        assert!(d.resolve("abcdef01").unwrap_err().contains("more than one"), "ambiguous");
        // The binary's one entry point: the printed prefix renders the closure the full hash does.
        assert_eq!(c.closure_for(printed, None).unwrap(), c.closure(&h1, None));
        assert!(c.closure_for("0123", None).is_err());
    }

    /// The reader says when it has fewer journals than nodes, and names a root it does not hold.
    #[test]
    fn fewer_journals_than_nodes_is_said_first_and_a_missing_root_is_a_hole() {
        let mut c = Corpus::default();
        let one = evidence(1, "op-1", "decided", None, None, "gateway:mcp/tools/call");
        c.add_journal("n1.log", &[one.into_bytes()]);
        c.add_trace("d.jsonl", &format!("{}\n", decision(1, None, None)), None);
        let out = c.closure(&"0".repeat(64), None);
        assert!(out.contains("INCOMPLETE: 1 journal(s) given, and the records name 2 node(s)"), "{out}");
        assert!(out.contains("is in none of the files given"), "{out}");
        assert!(out.contains("a trace without decisions.stats.json beside it reports none, which is not zero"), "{out}");
    }

    /// `find_in_trace` reads a trace as `add_trace` does — a line that is not a JSON object is not a record, `\r\n` is
    /// one line ending, a last line without a newline is still a line — and skips a line past
    /// [`MAX_TRACE_LINE_BYTES`] unread, counted (#692's review, finding 5).
    #[test]
    fn find_in_trace_agrees_with_add_trace_and_bounds_each_line() {
        let dir = std::env::temp_dir().join(format!("find-in-trace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("decisions.jsonl");
        let (a, b) = (decision(1, Some("r"), None), decision(2, Some("r"), None));
        let huge = format!("{{\"x\":\"{}\"}}", "y".repeat(MAX_TRACE_LINE_BYTES));
        std::fs::write(&path, format!("{a}\r\nnot json\n[1]\n{huge}\n{b}")).unwrap();
        let mut c = Corpus::default();
        c.add_trace("d", &std::fs::read_to_string(&path).unwrap(), None);
        let last = c.records.last().unwrap().hash.clone();
        let got = find_in_trace(&path, &last).unwrap();
        assert_eq!(got.line.as_deref(), Some(b.as_str()), "the last line, without a newline, is found");
        assert_eq!((got.exists, got.records, got.unparsed, got.oversized), (true, 1, 2, 1));
        let first = find_in_trace(&path, &c.records[0].hash).unwrap();
        assert_eq!(first.line.as_deref(), Some(a.as_str()), "a `\\r\\n` ending is stripped as `add_trace` strips it");
        // A last line ending in a bare `\r`: `str::lines` keeps it, so the hash is over the line with it.
        std::fs::write(&path, format!("{a}\n{b}\r")).unwrap();
        let mut c = Corpus::default();
        c.add_trace("d", &std::fs::read_to_string(&path).unwrap(), None);
        let with_cr = c.records.last().unwrap().hash.clone();
        assert_eq!(with_cr, content_hash(format!("{b}\r").as_bytes()), "add_trace keeps a final bare \\r");
        let got = find_in_trace(&path, &with_cr).unwrap();
        assert_eq!(got.line, Some(format!("{b}\r")), "find_in_trace resolves the hash add_trace gives it");
        let missing = find_in_trace(&dir.join("absent.jsonl"), &last).unwrap();
        assert!(!missing.exists, "a missing file is not an empty trace");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A real evidence record — serialised by `AeEvidence` itself, not hand-written — is attributed to the node that
    /// enforced it, so a chain across two nodes' journals is told apart by node and the fleet line counts them.
    #[cfg(all(feature = "gateway", feature = "tls"))]
    #[test]
    fn a_real_evidence_record_is_attributed_to_its_node() {
        use crate::agent::action_evaluator::{ActionEnvelope, ActionMapping, AeEvidence, Decision, Execution};
        let via = crate::NodeId::new("127.0.0.1", 7101).unwrap();
        let env = ActionEnvelope::builder("oidc:idp/alice", via, "tools/call", "tool:post@n1")
            .identities("op-1", "op-1/1")
            .mapping(ActionMapping::mapped("cat", "1"))
            .causal(crate::causal::CausalFields { correlation: Some("run-1".into()), parent: None })
            .build();
        let line = serde_json::to_vec(&AeEvidence::for_decision(&env, &Decision::permit("ok", "rev-1"), Execution::Attempted, "gateway:mcp/tools/call")).unwrap();
        let mut c = Corpus::default();
        c.add_journal("n1.log", &[line]);
        assert_eq!(c.records[0].node.as_deref(), Some("127.0.0.1:7101"));
        assert_eq!(c.records[0].kind, "decided");
        let out = c.chain("run-1");
        assert!(out.contains("@127.0.0.1:7101 point=gateway:mcp/tools/call correlation=run-1"), "{out}");
        assert!(c.closure(&c.records[0].hash.clone(), None).contains("the records name 1 node(s)"), "a journal-writing node is counted");
    }

    /// A copy of a journal is one journal: its records are counted as duplicates, it adds no node, and the fleet
    /// line is not satisfied by it. A record of the chain's operation under another correlation is reported.
    #[test]
    fn a_copied_journal_is_counted_as_duplicates_not_as_a_second_journal() {
        let mut c = Corpus::default();
        let one = evidence(1, "op-1", "decided", Some("run-1"), None, "gateway:mcp/tools/call");
        let again = evidence(2, "op-1", "execution", Some("run-2"), None, "gateway:mcp/tools/call");
        c.add_journal("n1.log", &[one.clone().into_bytes(), again.into_bytes()]);
        c.add_journal("n1-copy.log", &[one.clone().into_bytes()]);
        assert_eq!((c.files[1].records, c.files[1].duplicates), (0, 1));
        let out = c.closure(&content_hash(one.as_bytes()), Some(2));
        assert!(out.contains("INCOMPLETE: 1 journal(s) given for a fleet of 2 nodes"), "{out}");
        assert!(out.contains("1 duplicate(s) of an earlier file's records"), "{out}");
        let chain = c.chain("run-1");
        assert!(chain.contains("1 record(s) of these operations carry a different correlation"), "{chain}");
    }

    /// A journal file and a trace file are told apart by the journal's own frame, and a trace's sibling counters are
    /// read only beside a `decisions.jsonl`.
    #[test]
    fn files_are_sniffed_and_sibling_stats_read() {
        let dir = std::env::temp_dir().join(format!("closure-sniff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("decisions.jsonl"), format!("{}\n{}\n", decision(1, Some("r"), None), "not json")).unwrap();
        std::fs::write(dir.join("decisions.stats.json"), r#"{"recorded":1,"dropped_full":2,"dropped_bytes":0,"dropped_contended":1,"dropped_oversized":0,"held":1}"#).unwrap();
        let c = Corpus::load(&[dir.join("decisions.jsonl")]).unwrap();
        assert_eq!((c.files[0].kind, c.files[0].records, c.files[0].unparsed), (SourceKind::Trace, 1, 1));
        assert_eq!(c.files[0].dropped.as_ref().unwrap().values().sum::<u64>(), 3);
        assert!(Corpus::load(&[dir.join("missing")]).is_err());
        // A trace under another name in the same directory borrows no counters; a journal frame is read as a journal.
        std::fs::write(dir.join("other.jsonl"), format!("{}\n", decision(2, None, None))).unwrap();
        let o = Corpus::load(&[dir.join("other.jsonl")]).unwrap();
        assert!(o.files[0].dropped.is_none());
        let body = evidence(1, "op-1", "decided", None, None, "p");
        std::fs::write(dir.join("evidence.log"), crate::agent::journal::frame(body.as_bytes()).unwrap()).unwrap();
        let j = Corpus::load(&[dir.join("evidence.log")]).unwrap();
        assert_eq!((j.files[0].kind, j.files[0].records), (SourceKind::Journal, 1));
        // One that 2.x wrote is named as one, and not read as a trace with nothing in it.
        std::fs::write(dir.join("old.log"), [&(body.len() as u32).to_le_bytes()[..], body.as_bytes()].concat()).unwrap();
        assert!(Corpus::load(&[dir.join("old.log")]).is_err_and(|e| e.to_string().contains("a release before 3.0 or a later release wrote it")));
        std::fs::write(dir.join("empty"), b"").unwrap();
        let e = Corpus::load(&[dir.join("empty")]).unwrap();
        assert_eq!((e.files[0].kind, e.files[0].records), (SourceKind::Trace, 0));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
