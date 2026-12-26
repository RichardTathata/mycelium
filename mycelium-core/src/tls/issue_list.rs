//! **The issue list**, `issued.jsonl` beside the CA's key: a line for each key the CA has certified, under which name, and
//! when it was first certified. It is how the CA's host knows that a key it is asked to certify again is an old one: a
//! certificate made again keeps the key's **first** issue, which is what ranks a name's keys.
//!
//! One JSON object to a line, appended, never rewritten. No private byte is in it. A line cut short at the end of the file
//! (a crash while it was written) is passed over; any other line that cannot be read refuses the file.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

/// The list's file, in the CA's directory.
pub const ISSUE_LIST_FILE: &str = "issued.jsonl";

/// A certified key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Issued {
    /// `node:{ip}:{port}`, `token:{issuer}/{name}` or `consent:{issuer}/{name}`.
    pub name: String,
    /// The key's id, 64 hex digits (`docs/reference/signatures.md`): the pair's for a node.
    pub key_id: String,
    /// When the CA first certified this key for this name, ms since the epoch.
    pub first_issued_ms: u64,
    /// When that certificate ends, ms since the epoch.
    pub not_after_ms: u64,
}

impl Issued {
    pub(crate) fn new(name: String, key_id: String, first_issued_ms: u64, not_after_ms: u64) -> Self {
        Self { name, key_id, first_issued_ms, not_after_ms }
    }
}

/// Every line of the list in `ca_dir`; none when there is no list.
pub fn read(ca_dir: &Path) -> Result<Vec<Issued>, String> {
    let text = match std::fs::read_to_string(ca_dir.join(ISSUE_LIST_FILE)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("it cannot be read: {e}")),
    };
    parse(&text)
}

/// [`read`], over the file's text.
pub fn parse(text: &str) -> Result<Vec<Issued>, String> {
    let whole = text.rfind('\n').map_or("", |end| &text[..end]);
    whole.lines().enumerate().filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("line {} is not an issued key: {e}", i + 1)))
        .collect()
}

/// The key that replaced `name`'s key first issued at `first_issued_ms`: a later first issue for the same name.
pub fn replaced_by<'a>(list: &'a [Issued], name: &str, first_issued_ms: u64) -> Option<&'a Issued> {
    list.iter().filter(|i| i.name == name && i.first_issued_ms > first_issued_ms).max_by_key(|i| i.first_issued_ms)
}

/// Add a line, on disk before this returns. What a crash left of a line is dropped first, so the lines after it can be read.
pub(crate) fn append(ca_dir: &Path, issued: &Issued) -> std::io::Result<()> {
    let path = ca_dir.join(ISSUE_LIST_FILE);
    let mut options = std::fs::OpenOptions::new();
    options.append(true).read(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&path)?;
    let mut held = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut held)?;
    let whole = held.iter().rposition(|c| *c == b'\n').map_or(0, |i| i + 1);
    if whole < held.len() {
        file.set_len(whole as u64)?;
    }
    let mut line = serde_json::to_string(issued).map_err(std::io::Error::other)?;
    line.push('\n');
    file.write_all(line.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issued(name: &str, key: &str, at: u64) -> Issued {
        Issued::new(name.into(), key.into(), at, 9)
    }

    #[test]
    fn a_line_cut_short_is_dropped_and_any_other_bad_line_refuses_the_list() {
        let dir = std::env::temp_dir().join(format!("myc-issue-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir), Ok(vec![]), "no list");
        let (a, b) = (issued("node:10.0.0.7:7946", "aa", 1), issued("token:fleet/svc", "bb", 2));
        append(&dir, &a).unwrap();
        let path = dir.join(ISSUE_LIST_FILE);
        let whole = std::fs::read_to_string(&path).unwrap();
        assert_eq!(whole, "{\"name\":\"node:10.0.0.7:7946\",\"key_id\":\"aa\",\"first_issued_ms\":1,\"not_after_ms\":9}\n", "the format");
        std::fs::write(&path, format!("{whole}{}", &whole[..20])).unwrap();
        assert_eq!(read(&dir), Ok(vec![a.clone()]), "a crash cut the second line short");
        append(&dir, &b).unwrap();
        assert_eq!(read(&dir), Ok(vec![a, b]));
        std::fs::write(&path, format!("{}\n{whole}", &whole[..20])).unwrap();
        assert!(read(&dir).unwrap_err().contains("line 1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_key_is_replaced_by_a_later_first_issue_for_the_same_name_alone() {
        let list = [issued("n", "aa", 1), issued("n", "bb", 5), issued("m", "cc", 9)];
        assert_eq!(replaced_by(&list, "n", 1).map(|i| i.key_id.as_str()), Some("bb"));
        assert_eq!(replaced_by(&list, "n", 5), None);
    }
}
