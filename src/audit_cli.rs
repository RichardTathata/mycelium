//! `mycelium audit evidence`, `note`, `branch` and `verify`: a node's audit log as a file, a note on it by other nodes now, the node's word on a second
//! history, and the check of such a file.
//!
//! **`verify` starts nothing and asks nobody.** It reads the file and the CA certificates it is given ([`check`]), and nothing else: no
//! configuration, no data directory, no network, no runtime. The others ask a gateway.

use crate::identity_cli::Gateway;
use crate::EvidenceReport;
use serde_json::{json, Value};

/// The largest evidence file `verify` reads if it is not told otherwise, MiB: it holds the whole of it in memory.
pub const FILE_MAX_MIB: u64 = 256;

/// What `evidence` says before the file leaves the operator's hands.
pub const LEAVES_THE_FLEET: &str = "\
what leaves the fleet with this file, for whoever reads it:
  - every record of the log: who did what to what and when, with the details (principals, targets, `detail`)
  - the certificates of the node and its witnesses, with their addresses, and the revocations with their reasons
  - with each witness's note the names of the other nodes it noted in the same record, up to 64, and how far their logs went
read it before you hand it on; nothing can be taken out of it without `verify` saying so";

/// Read a plain file of at most `mib` MiB: no device, pipe or directory, which may have no end.
pub fn read_file(path: &str, mib: u64) -> Result<String, String> {
    use std::io::Read as _;
    let of = |e: std::io::Error| format!("{path}: {e}");
    if !std::fs::metadata(path).map_err(of)?.is_file() {
        return Err(format!("{path}: it is not a plain file"));
    }
    let (mut text, max) = (String::new(), mib.saturating_mul(1 << 20));
    std::fs::File::open(path).map_err(of)?.take(max.saturating_add(1)).read_to_string(&mut text).map_err(of)?;
    if text.len() as u64 > max {
        return Err(format!("{path}: it is over {mib} MiB, and is read into memory whole: give --max-mib if there is room"));
    }
    Ok(text)
}

/// How `verify` ends: 0 where the report holds, 3 where it holds and the node has explained a second history, 1 where it does not.
pub fn exit_code(report: &EvidenceReport) -> i32 {
    match (report.holds(), report.explained_branches.is_empty()) {
        (true, true) => 0,
        (true, false) => 3,
        _ => 1,
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    /// A file is read up to a limit, and only a plain one: a device or a directory has no end, or none that can be told.
    #[test]
    fn only_a_plain_file_within_the_limit_is_read() {
        let path = std::env::temp_dir().join(format!("myc-evidence-read-{}", std::process::id()));
        let p = path.to_str().unwrap();
        std::fs::write(&path, vec![b'x'; (1 << 20) + 1]).unwrap();
        let (over, within) = (read_file(p, 1), read_file(p, 2));
        std::fs::remove_file(&path).unwrap();
        assert!(over.is_err_and(|e| e.contains("over 1 MiB") && e.contains("--max-mib")));
        assert_eq!(within.map(|t| t.len()), Ok((1 << 20) + 1));
        for no_file in [std::env::temp_dir().to_str().unwrap(), "/dev/zero"] {
            assert!(read_file(no_file, 1).is_err(), "{no_file}");
        }
    }
}
