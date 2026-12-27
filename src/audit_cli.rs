//! `mycelium audit evidence`, `note`, `branch` and `verify`: a node's audit log as a file, a note on it by other nodes now, the node's word on a second
//! history, and the check of such a file.
//!
//! **`verify` starts nothing and asks nobody.** It reads the file and the CA certificates it is given ([`check`]), and nothing else: no
//! configuration, no data directory, no network, no runtime. The others ask a gateway.

use crate::identity_cli::Gateway;
use crate::EvidenceReport;
use serde_json::{json, Value};

/// The largest evidence file `verify` reads.
pub const FILE_MAX: u64 = 4 << 30;

/// Check the evidence file `text` against the CA certificates in `cas`, each the name and the PEM text of a file.
pub fn check(text: &str, cas: &[(String, String)]) -> Result<EvidenceReport, String> {
    let mut ders = Vec::new();
    for (name, pem) in cas {
        let found = mycelium_core::tls::certificates_in_pem(pem).map_err(|e| format!("{name}: {e}"))?;
        if found.is_empty() {
            return Err(format!("{name}: it holds no certificate"));
        }
        ders.extend(found);
    }
    if ders.is_empty() {
        return Err("no CA certificate is given: without one a file proves nothing, whoever made it".into());
    }
    crate::verify_evidence(text, &ders)
}

/// `node`'s audit stream as an evidence file, from the gateway.
pub async fn evidence(gateway: &Gateway, node: Option<&str>) -> Result<String, String> {
    gateway.text("gateway/audit/evidence", node).await
}

/// Ask for notes on the gateway's node's stream now.
pub async fn note(gateway: &Gateway) -> Result<Value, String> {
    gateway.post_empty("gateway/audit/note").await
}

/// What [`note`] answered, to read.
pub fn note_text(v: &Value) -> String {
    let field = |v: &Value, f: &str| v[f].as_str().unwrap_or("?").chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let mut out = format!("the audit log of {} is at seq {}; {} other node(s) noted it now:\n", field(v, "node"), v["seq"], v["noted_by"]);
    for a in v["asked"].as_array().into_iter().flatten() {
        out += &match a["at_ms"].as_u64() {
            Some(at) => format!("  {}  saw it up to seq {} at {}\n", field(a, "witness"), a["seq"], mycelium_core::tls::utc(at)),
            None => format!("  {}  did not: {}\n", field(a, "witness"), field(a, "error")),
        };
    }
    if v["noted_by"].as_u64() == Some(0) {
        out += "nobody but the node itself can vouch for its latest records\n";
    }
    out
}

/// Say in the gateway's node's log that the histories through `points` (each a seq and a content hash) were its own too, and why.
pub async fn branch(gateway: &Gateway, points: &[(u64, String)], reason: &str) -> Result<Value, String> {
    let branches: Vec<Value> = points.iter().map(|(seq, hash)| json!({ "seq": seq, "content_hash": hash })).collect();
    gateway.post_json("gateway/audit/branch", &json!({ "branches": branches, "reason": reason })).await
}

/// One JSON document for `--format json`.
pub fn document(command: &str, fields: Value) -> Value {
    let mut doc = json!({ "schema": "mycelium.audit/1", "command": command });
    if let (Some(doc), Value::Object(fields)) = (doc.as_object_mut(), fields) {
        doc.extend(fields);
    }
    doc
}
