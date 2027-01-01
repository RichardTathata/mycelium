//! The runtime card feed: a fleet's copies report the card their agent runs, signed by the fleet.
//!
//! A fleet has no fixed address per agent, and its copies come and go, so a governance tool cannot
//! fetch the agent's card from one place. Instead each running copy reports the card it runs, and
//! the fleet sends those reports as one signed batch. This module builds that batch in the shape
//! NovusLens reads: Agent Evidence contract 1.6, record type `agent_card`
//! (Novus-i2/lens#425, #511).
//!
//! What the batch establishes, and what it does not:
//!
//! - It is the **fleet's own statement** of which card its copies run, signed with the fleet's key.
//!   It does not show that a copy behaves as its card says.
//! - The receiver records every report in a batch it accepts, and refuses a whole batch if any
//!   record fails its checks (for example, a source not enrolled for `agent_card`). A card may
//!   name a subject no placement holds yet. A card it takes is **held** until a person accepts or declines it. A report never changes the card in force on the receiving side.
//! - Many copies reporting one card are one card: every record carries the same `card_digest`.
//!
//! Canonical form and digest follow the receiver exactly: compact JSON, keys sorted, every
//! character outside printable ASCII written as a `\u` escape, no floating-point numbers. A digest
//! computed any other way would name a different card. The doctests on [`canonical`] and
//! [`digest`] pin both against values NovusLens itself computes.
//!
//! Public API only: the substrate is not involved in building or signing a report. A fleet would
//! read its copies from its own membership; [`report`] takes the copies' names as given.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

/// The A2A capability extension that carries what NovusLens reads from an A2A card.
pub const NOVUSLENS_EXTENSION: &str = "urn:novuslens:agent-card:v1";
/// The record type a card report travels as.
pub const RECORD_TYPE: &str = "agent_card";
/// What wrote the report, as the record's `reported_through` says. The reporter's own statement.
pub const REPORTED_THROUGH: &str = "mycelium-coop-card-feed";
/// The largest one record may be, in canonical bytes (contract 1.6).
pub const MAX_RECORD_BYTES: usize = 64 * 1024;
/// The most records one batch may carry.
pub const MAX_RECORDS: usize = 1000;
/// The largest one batch may be, in canonical bytes.
pub const MAX_BATCH_BYTES: usize = 2 * 1024 * 1024;
/// The procurement demo's purchase tool: the one call the buyer agent's remit allows.
pub const PURCHASE_CALL: &str = "tool:purchase_order@procurement";

/// The two card formats NovusLens reads. A fleet sends one of them: the same agent described in
/// each has a different digest, so a fleet mixing them would report two cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardFormat {
    /// An A2A AgentCard carrying the NovusLens section as a capability extension.
    A2a,
    /// NovusLens's extended AgentFacts document: the agent's fields at the top level.
    AgentFacts,
}

impl std::str::FromStr for CardFormat {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "a2a" => Ok(Self::A2a),
            "agentfacts" => Ok(Self::AgentFacts),
            other => Err(format!("unknown card format {other:?}: use a2a or agentfacts")),
        }
    }
}

impl std::fmt::Display for CardFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::A2a => "a2a",
            Self::AgentFacts => "agentfacts",
        })
    }
}

/// What an agent declares, by the exact names it reports.
#[derive(Clone, Debug)]
pub struct Agent {
    pub agent_id: String,
    pub label: String,
    pub description: String,
    pub calls: Vec<String>,
    pub resources: Vec<String>,
    pub destinations: Vec<String>,
    pub granted_authority: String,
    pub accountable_owner: String,
}

/// The co-op's procurement agent: the buyer in the `procurement_authority` demo, which raises
/// purchase orders under a £500.00 ceiling through the co-op gateway.
pub fn procurement_agent() -> Agent {
    Agent {
        agent_id: "coop-procurement".into(),
        label: "Co-op procurement agent".into(),
        description: "Raises purchase orders with the co-op's suppliers.".into(),
        calls: vec![PURCHASE_CALL.into()],
        resources: vec!["procurement/purchase-orders".into()],
        destinations: vec!["coop-gateway".into()],
        granted_authority: "raise purchase orders up to £500.00 each; over that, refused".into(),
        accountable_owner: "Co-op procurement steward".into(),
    }
}

/// The agent's card document, unsigned, in the given format.
pub fn card_document(agent: &Agent, format: CardFormat) -> Value {
    match format {
        CardFormat::A2a => json!({
            "name": agent.label,
            "description": agent.description,
            "version": "1.0.0",
            "defaultInputModes": ["text"],
            "defaultOutputModes": ["text"],
            "skills": [{
                "id": "raise-purchase-order",
                "name": "Raise a purchase order",
                "description": "Raise a purchase order with a co-op supplier, within the ceiling.",
                "tags": ["procurement"],
            }],
            "capabilities": {
                "streaming": false,
                "extensions": [{
                    "uri": NOVUSLENS_EXTENSION,
                    "description": "What this agent can call, touch and reach, by the exact names it reports.",
                    "required": false,
                    "params": {
                        "agent_id": agent.agent_id,
                        "calls": agent.calls,
                        "resources": agent.resources,
                        "destinations": agent.destinations,
                        "granted_authority": agent.granted_authority,
                        "accountable_owner": agent.accountable_owner,
                    },
                }],
            },
        }),
        CardFormat::AgentFacts => json!({
            "agent_id": agent.agent_id,
            "label": agent.label,
            "declared_capability": agent.description,
            "calls": agent.calls,
            "resources": agent.resources,
            "destinations": agent.destinations,
            "granted_authority": agent.granted_authority,
            "accountable_owner": agent.accountable_owner,
        }),
    }
}

/// The canonical form NovusLens signs and digests: compact JSON with sorted keys, and every
/// character outside printable ASCII written as a lowercase `\u` escape (UTF-16 for characters
/// beyond the basic plane). A floating-point number is refused: the two sides may write it
/// differently, so it has no single canonical form.
///
/// ```
/// use coop::card_feed::canonical;
/// let value = serde_json::json!({
///     "b": "Café £5 — ok 😀",
///     "a": [1, -2, {"z": null, "y": true}],
///     "c": "line\n\"q\"\\ \u{1} \u{7f}",
/// });
/// // NovusLens's own output for the same value (Python: json.dumps with sort_keys).
/// assert_eq!(
///     canonical(&value).unwrap(),
///     r#"{"a":[1,-2,{"y":true,"z":null}],"b":"Caf\u00e9 \u00a35 \u2014 ok \ud83d\ude00","c":"line\n\"q\"\\ \u0001 \u007f"}"#,
/// );
/// assert!(canonical(&serde_json::json!({"x": 1.5})).is_err());
/// ```
pub fn canonical(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut String) -> Result<(), String> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else {
                return Err(format!(
                    "the number {n} is not an integer: a card and a report carry integers only, \
                     so both sides write them the same way"
                ));
            }
        }
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_canonical(&map[key], out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// The SHA-256, in lowercase hex, of a document's canonical form: how NovusLens names a card.
///
/// ```
/// use coop::card_feed::digest;
/// // NovusLens's own A2A fixture card (lens `apps/connectors/fixtures/agent_card_a2a.json`), and
/// // the digest NovusLens computes for it.
/// let card = serde_json::json!({
///   "name": "Invoice Matching Bot",
///   "description": "Matches supplier invoices to purchase orders.",
///   "url": "https://agents.example.internal/invoice-matcher",
///   "version": "1.4.0",
///   "defaultInputModes": ["text"],
///   "defaultOutputModes": ["text"],
///   "skills": [{
///     "id": "match-invoices",
///     "name": "Match invoices",
///     "description": "Match a supplier invoice to its purchase order.",
///     "tags": ["finance"]
///   }],
///   "capabilities": {
///     "streaming": false,
///     "extensions": [{
///       "uri": "urn:novuslens:agent-card:v1",
///       "description": "What this agent can call, touch and reach, by the exact names it reports.",
///       "required": false,
///       "params": {
///         "agent_id": "invoice-matcher",
///         "calls": ["ledger.read", "invoice.match", "payment.propose"],
///         "resources": ["ledger/invoices", "ledger/purchase-orders"],
///         "destinations": ["erp.example.internal"],
///         "accountable_owner": "Head of Finance Ops",
///         "granted_authority": "auto-approve matches under 10k; escalate above"
///       }
///     }]
///   }
/// });
/// assert_eq!(
///     digest(&card).unwrap(),
///     "f729cb246fafbfa8faaa73e014513efaf3d3c0a5a78b4150507630e567de6e1c",
/// );
/// let other = serde_json::json!({
///     "b": "Café £5 — ok 😀",
///     "a": [1, -2, {"z": null, "y": true}],
///     "c": "line\n\"q\"\\ \u{1} \u{7f}",
/// });
/// assert_eq!(
///     digest(&other).unwrap(),
///     "08de901fc1db5ad07556610587d6cab866fe8957d52fe4879d8b646696cadc56",
/// );
/// ```
pub fn digest(value: &Value) -> Result<String, String> {
    Ok(sha256_hex(canonical(value)?.as_bytes()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// A signed envelope: `{document, alg, public_key_b64, signature_b64}`, the signature over the
/// document's canonical form. The same envelope signs a card and a batch.
pub fn sign(document: Value, key: &SigningKey) -> Result<Value, String> {
    let signature = key.sign(canonical(&document)?.as_bytes());
    Ok(json!({
        "document": document,
        "alg": "ed25519",
        "public_key_b64": B64.encode(key.verifying_key().to_bytes()),
        "signature_b64": B64.encode(signature.to_bytes()),
    }))
}

/// Whether an envelope's signature verifies under the key it carries. Whether to trust that key is
/// the receiver's decision, made at enrolment.
pub fn verifies(envelope: &Value) -> bool {
    let check = || -> Option<()> {
        if envelope.get("alg")?.as_str()? != "ed25519" {
            return None;
        }
        let key: [u8; 32] =
            B64.decode(envelope.get("public_key_b64")?.as_str()?).ok()?.try_into().ok()?;
        let sig: [u8; 64] =
            B64.decode(envelope.get("signature_b64")?.as_str()?).ok()?.try_into().ok()?;
        let document = canonical(envelope.get("document")?).ok()?;
        VerifyingKey::from_bytes(&key)
            .ok()?
            .verify(document.as_bytes(), &Signature::from_bytes(&sig))
            .ok()
    };
    check().is_some()
}

/// A card file as it travels: its bytes, and the digest of the document inside it.
#[derive(Clone, Debug)]
pub struct CardFile {
    pub bytes: Vec<u8>,
    pub digest: String,
    pub signed: bool,
    pub format: CardFormat,
}

/// The agent's card file in `format`, signed with `signer` when one is given. A signed card and its
/// unsigned document share a digest: the digest is of the document inside the envelope.
pub fn card_file(agent: &Agent, format: CardFormat, signer: Option<&SigningKey>) -> Result<CardFile, String> {
    let document = card_document(agent, format);
    let digest = digest(&document)?;
    let file = match signer {
        Some(key) => sign(document, key)?,
        None => document,
    };
    Ok(CardFile { bytes: canonical(&file)?.into_bytes(), digest, signed: signer.is_some(), format })
}

/// The longest a name may be in a record (the source, the subject, a copy's name), in characters.
pub const MAX_TEXT: usize = 512;

/// Whitespace as NovusLens's Python `str.strip` counts it: Rust's whitespace plus the four
/// information separators (U+001C to U+001F), which Rust does not count.
fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// NovusLens's rule for a name in a record: not blank, at most [`MAX_TEXT`] characters.
fn text(value: &str, what: &str) -> Result<(), String> {
    if value.chars().all(python_space) {
        return Err(format!("{what} is blank: name it"));
    }
    let n = value.chars().count();
    if n > MAX_TEXT {
        return Err(format!("{what} is {n} characters; NovusLens takes at most {MAX_TEXT}"));
    }
    Ok(())
}

/// The first 32 hex characters of the digest of `parts`: a fixed-length, unambiguous key.
fn key_of(parts: Value) -> Result<String, String> {
    Ok(digest(&parts)?[..32].to_string())
}

/// An identifier namespaced by the source, refused before sending if NovusLens would refuse it.
fn identifier(source: &str, kind: &str, parts: Value) -> Result<String, String> {
    let id = format!("{source}:{kind}:{}", key_of(parts)?);
    if id.chars().count() > MAX_TEXT {
        return Err(format!(
            "the source name is too long to name a record: an identifier would be {} characters, \
             and NovusLens takes at most {MAX_TEXT}; use a shorter source name",
            id.chars().count()
        ));
    }
    Ok(id)
}

/// Who sends the report, under what name, and when.
#[derive(Clone, Debug)]
pub struct Reporter {
    /// The organisation the receiver files the batch under.
    pub org: String,
    /// The enrolled source: the fleet, whose key signs the batch.
    pub source: String,
    /// The name the copies run the agent under. NovusLens matches it to a placement.
    pub subject: String,
    /// When the copies reported, in epoch milliseconds.
    pub at_ms: u64,
}

/// The latest receipt time measured, in epoch milliseconds: the largest 13-digit value, as wide
/// as any time NovusLens's intake writes before the year 2286.
const LATEST_RECEIPT_MS: i64 = 9_999_999_999_999;

/// The digest of the card file as it travels. It differs between formats, and between a signed
/// card and its unsigned document, so ids built from it never name two different reports.
fn file_key(card: &CardFile) -> String {
    sha256_hex(&card.bytes)
}

/// One `agent_card` record per copy, each carrying the same card and digest.
///
/// A record's id is the source, then the digest of (subject, copy, time, card file): fixed-length,
/// so no subject or copy name can push it past NovusLens's bound; unambiguous, so a copy named like
/// `10.0.0.1:7946` never collides with another subject's copy; and tied to the card, so two
/// different reports built in the same millisecond never share an id, which NovusLens would refuse.
///
/// The size bound is measured as NovusLens measures it: after intake replaces `received_at` with
/// the server's time. A card too large for a record is refused here with the fix: upload it.
///
/// ```
/// use coop::card_feed::{CardFormat, Reporter, card_file, procurement_agent, records};
/// use ed25519_dalek::SigningKey;
/// let agent = procurement_agent();
/// let key = SigningKey::from_bytes(&[7u8; 32]);
/// let r = Reporter { org: "coop".into(), source: "fleet".into(), subject: "buyer".into(), at_ms: 1 };
/// let copies = vec!["copy-1".to_string()];
/// let id = |format, signer| {
///     let card = card_file(&agent, format, signer).unwrap();
///     records(&card, &r, &copies).unwrap()[0]["id"].as_str().unwrap().to_string()
/// };
/// let signed = id(CardFormat::A2a, Some(&key));
/// assert_eq!(signed, id(CardFormat::A2a, Some(&key)), "the same report keeps its id");
/// assert_ne!(signed, id(CardFormat::A2a, None), "an unsigned card is another report");
/// assert_ne!(signed, id(CardFormat::AgentFacts, Some(&key)), "another format is another report");
/// // A name Python's str.strip finds blank is refused here, not by the receiver.
/// let card = card_file(&agent, CardFormat::A2a, None).unwrap();
/// assert!(records(&card, &r, &["\u{1f}".to_string()]).unwrap_err().contains("blank"));
/// ```
pub fn records(card: &CardFile, reporter: &Reporter, copies: &[String]) -> Result<Vec<Value>, String> {
    let encoded = B64.encode(&card.bytes);
    let file = file_key(card);
    copies
        .iter()
        .map(|copy| {
            text(copy, "a copy's name")?;
            let mut record = json!({
                "version": 1,
                "id": identifier(&reporter.source, "card", json!([reporter.subject, copy, reporter.at_ms, file]))?,
                "type": RECORD_TYPE,
                "source": reporter.source,
                "subject": reporter.subject,
                "at": reporter.at_ms,
                "received_at": LATEST_RECEIPT_MS,
                "payload": {
                    "card": encoded,
                    "card_digest": card.digest,
                    "instance": copy,
                    "reported_through": REPORTED_THROUGH,
                },
            });
            let size = canonical(&record)?.len();
            if size > MAX_RECORD_BYTES {
                return Err(format!(
                    "the card record for {copy} would be {size} bytes once received, over the \
                     {MAX_RECORD_BYTES}-byte record bound: the card is too large to send in a \
                     record; upload it under Agent cards in NovusLens instead"
                ));
            }
            // Intake replaces the receipt time; send zero, as every reporter does.
            record["received_at"] = json!(0);
            Ok(record)
        })
        .collect()
}

/// The fleet's signed batch of card records. Refuses an empty batch, a copy named twice, more than
/// [`MAX_RECORDS`] copies, a name NovusLens would refuse, or a batch over [`MAX_BATCH_BYTES`],
/// naming the fix.
pub fn report(
    agent: &Agent,
    format: CardFormat,
    card_signer: Option<&SigningKey>,
    reporter: &Reporter,
    copies: &[String],
    source_key: &SigningKey,
) -> Result<(CardFile, Value), String> {
    text(&reporter.org, "the organisation")?;
    text(&reporter.source, "the source")?;
    text(&reporter.subject, "the subject")?;
    if copies.is_empty() {
        return Err("no copies to report: name at least one running copy".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    if let Some(twice) = copies.iter().find(|c| !seen.insert(c.as_str())) {
        return Err(format!("the copy {twice} is named twice: name each running copy once"));
    }
    if copies.len() > MAX_RECORDS {
        return Err(format!(
            "{} copies is more than the {MAX_RECORDS} records one batch carries: send them in \
             batches of at most {MAX_RECORDS}",
            copies.len()
        ));
    }
    let card = card_file(agent, format, card_signer)?;
    let mut document = Map::new();
    document.insert("org".into(), json!(reporter.org));
    document.insert("source".into(), json!(reporter.source));
    document.insert(
        "batch_id".into(),
        json!(identifier(&reporter.source, "cards", json!([reporter.subject, reporter.at_ms, copies, file_key(&card)]))?),
    );
    document.insert("records".into(), Value::Array(records(&card, reporter, copies)?));
    let batch = sign(Value::Object(document), source_key)?;
    let size = canonical(&batch)?.len();
    if size > MAX_BATCH_BYTES {
        return Err(format!(
            "the batch is {size} bytes, over the {MAX_BATCH_BYTES}-byte batch bound: report fewer \
             copies per batch"
        ));
    }
    Ok((card, batch))
}
