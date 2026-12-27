//! **What the two grant journals hold is marked as 3.0's**: `grants/uses.journal`, the uses this node's doors made of grants
//! ([`super::grant_use`]), and `grants/decisions.journal`, the answers it gave to requests ([`super::grant_spent`]).
//!
//! Each entry is a JSON object with `"v": 3`. An entry of Mycelium 2.x has no `v`, and a node that finds one does not start
//! ([`check`], in `preflight`, so `mycelium doctor` says it too). Reading such a file as empty would forget, with no word, that
//! a grant was used, and forgetting a use is how a call runs twice. The operator moves the old directory away and starts with
//! an empty one. That forgets the same uses, and is safe: no grant signed for 2.x verifies here, so there is none left that
//! could be used again.

use crate::error::GossipError;
use crate::node_id::NodeId;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The mark. Its absence is 2.x's.
const FORM: u8 = 3;

#[derive(Serialize)]
struct Written<'a, E> {
    v: u8,
    #[serde(flatten)]
    entry: &'a E,
}

#[derive(Deserialize)]
struct Marked<E> {
    v: u8,
    #[serde(flatten)]
    entry: E,
}

/// `entry` as a journal holds it.
pub(crate) fn encode<E: Serialize>(entry: &E) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&Written { v: FORM, entry }).map_err(|e| e.to_string())
}

/// The entry in `bytes`; `None` for one that does not decode, or is of another form.
pub(crate) fn decode<E: DeserializeOwned>(bytes: &[u8]) -> Option<E> {
    serde_json::from_slice::<Marked<E>>(bytes).ok().filter(|m| m.v == FORM).map(|m| m.entry)
}

/// `{base_path}/{node}/grants/uses.journal`.
pub(crate) fn uses_path(base: &Path, node: &NodeId) -> PathBuf {
    base.join(node.to_string()).join("grants").join("uses.journal")
}

/// `{base_path}/{node}/grants/decisions.journal`.
pub(crate) fn decisions_path(base: &Path, node: &NodeId) -> PathBuf {
    base.join(node.to_string()).join("grants").join("decisions.journal")
}

/// An entry as 2.x wrote it: an object with `e`, and no `v`.
fn of_2x(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes).is_ok_and(|v| v["e"].is_string() && v.get("v").is_none())
}

/// **Refuses the start of a node whose grant journals Mycelium 2.x wrote**, naming the file. It reads them and changes
/// nothing. A file that cannot be read is the journal's own opening's to refuse.
pub(crate) fn check(base: &Path, node: &NodeId) -> Result<(), GossipError> {
    for (path, holds) in [(uses_path(base, node), "which grants were used"), (decisions_path(base, node), "which grant requests were answered")] {
        if super::journal::read_journal(&path).is_ok_and(|entries| entries.iter().any(|e| of_2x(e))) {
            return Err(GossipError::InvalidField {
                field: "persistence",
                reason: format!(
                    "{} was written by Mycelium 2.x and records {holds}, in a form 3.0 does not read. Move {} away and start with an \
                     empty directory: no grant of 2.x counts in 3.0, so none can be used again (docs/guide/deprecations.md §280)",
                    path.display(), base.display()
                ),
            });
        }
    }
    Ok(())
}
