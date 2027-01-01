//! **What the two grant journals hold is marked as 3.0's**: `grants/uses.journal`, the uses this node's doors made of grants
//! ([`super::grant_use`]), and `grants/decisions.journal`, the answers it gave to requests ([`super::grant_spent`]).
//!
//! Each entry is a JSON object with `"v": 3`. An entry of Mycelium 2.x has no `v`, and a node that finds one does not start
//! ([`check`], in `preflight`, so `mycelium doctor` says it too). Reading such a file as empty would forget, with no word, that
//! a grant was used, and forgetting a use is how a call runs twice. The operator moves the node's old data away, not
//! its certificates. That forgets the same uses, and is safe: no grant signed for 2.x verifies here, so there is none left that
//! could be used again. An entry with a `v` of a later form refuses the start too, and there the uses do count.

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

/// `entry` as a journal holds it: these two, and the calls a gateway issued ([`super::call_journal`]).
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

/// The kinds of entry the two grant journals hold (`e`). A journal with another one is a later version's, as one with another `v` is.
const KINDS: [&str; 7] = ["used", "released", "ended", "issued", "answered", "withdrawn", "dropped"];

/// **The times the journal at `path` says this node has read**, for the clock it decides by ([`DecisionClock::was`]): when each entry was written, and
/// by which time it dropped those that had ended. None for a file that is not there or cannot be read, which whoever opens it says.
///
/// [`DecisionClock::was`]: mycelium_core::decision_clock::DecisionClock::was
pub(crate) fn readings(path: &Path) -> Vec<u64> {
    let entries = if path.exists() { super::journal::read_journal(path).unwrap_or_default() } else { Vec::new() };
    entries
        .iter()
        .filter_map(|bytes| {
            let entry: serde_json::Value = serde_json::from_slice(bytes).ok()?;
            // A remembered ending says until when it counts, which is a grant's longest life after it was seen.
            entry["at_ms"].as_u64().or_else(|| (entry["e"] == "ended").then(|| entry["until_ms"].as_u64())??.checked_sub(crate::mandate::grant::GRANT_TTL_CAP_SECS * 1_000))
        })
        .collect()
}

/// What wrote an entry that is not of this form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Other {
    /// Mycelium 2.x: an entry with no `v`.
    Older,
    /// Something after this: an entry with another `v`, or of a kind this one does not know.
    Newer,
}

fn of_another_form(bytes: &[u8]) -> Option<Other> {
    let entry: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let known = KINDS.contains(&entry["e"].as_str()?);
    match entry.get("v") {
        None => Some(Other::Older),
        Some(v) => (!known || v.as_u64() != Some(u64::from(FORM))).then_some(Other::Newer),
    }
}

/// **Refuses the start of a node whose grant journals it cannot take over whole**, naming the file: one Mycelium 2.x wrote, one
/// with entries of a later form, and one that cannot be read. It changes nothing. A use forgotten quietly is what these files are
/// against, so what is not understood is never passed over.
pub(crate) fn check(base: &Path, node: &NodeId) -> Result<(), GossipError> {
    let refuse = |reason: String| Err(GossipError::InvalidField { field: "persistence", reason });
    for (path, holds) in [(uses_path(base, node), "which grants were used"), (decisions_path(base, node), "which grant requests were answered")] {
        let older = |path: &Path| format!(
            "{} was written by Mycelium 2.x and records {holds}, in a form 3.0 does not read. Move {} away, and {} with it, and keep \
             the certificates where they are: a node without them makes a new CA, which is another fleet. No grant of 2.x counts in \
             3.0, so none can be used again (docs/guide/deprecations.md §280)",
            path.display(), base.join(node.to_string()).display(), base.join("identity").display()
        );
        let entries = match super::journal::read_journal(&path) {
            Ok(entries) => entries,
            // A 2.x node laid its records out in another way too, and its operator is to be told what to do, not that a file is damaged.
            Err(_) if super::journal::read_as_2_x(&path).iter().any(|e| of_another_form(e) == Some(Other::Older)) => return refuse(older(&path)),
            Err(e) => return refuse(format!("{} records {holds} and cannot be read: {e}. Without it a grant could be used again", path.display())),
        };
        match entries.iter().find_map(|e| of_another_form(e)) {
            None => {}
            Some(Other::Older) => return refuse(older(&path)),
            Some(Other::Newer) => return refuse(format!(
                "{} records {holds} and holds entries a later version of Mycelium wrote, which this one does not read. Start the node with \
                 that version: without those entries a grant could be used again",
                path.display()
            )),
        }
    }
    Ok(())
}
