//! **Whether a partner's answer says that a call did not run.**
//!
//! A partner answers a federated call at its `/a2a` door with a JSON-RPC error, or at its auth layer with an HTTP status and
//! a reason. Some of them are refusals, made before anything ran. Others say that the partner itself does not know: its provider did not
//! answer in time, or stopped a call that was running. A caller that takes the second for the first sends a call again that
//! may have run. So one table holds every code, and what is not in it is unknown.

/// What an answer that is no result says about the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PartnerSays {
    /// It was refused before anything ran.
    Refused,
    /// It may have run.
    Unknown,
}

use PartnerSays::{Refused, Unknown};

/// Every JSON-RPC code in the sources of this crate. A new one needs a row: `every_code_of_the_doors_is_in_the_table` fails
/// without it. Where a code has more than one use, the row is for the one that knows least.
const CODES: &[(i64, PartnerSays)] = &[
    (-32700, Refused), // not JSON
    (-32601, Refused), // no such method or tool
    (-32602, Refused), // invalid parameters, an unknown skill, a client's signature
    (-32603, Unknown), // a send whose provider did not answer, or whose record is undecided
    (-32000, Unknown), // a dispatch that timed out, at the other doors
    (-32001, Refused), // no such task or skill
    (-32002, Unknown), // the task is complete already: something ran
    (-32003, Refused), // the federation edge's refusal, or the provider's; see REASONS
    (-32004, Refused), // the edge is at capacity, or a method it does not serve; see REASONS
    (-32005, Refused), // a part of a type no skill reads
    (-32010, Refused), // the provider's own check
    (-32020, Refused), // the gateway's refusals before it sends: no caller context …
    (-32021, Refused), // … a provider without one
    (-32022, Refused), // the caller context, refused where the provider receives it
    (-32023, Refused), // … too large
    (-32024, Refused), // … the token exchange
    (-32025, Refused), // … a record its disk did not take
    (-32026, Refused), // … cancelled before it was sent
    (-32027, Refused), // … its store is full
    (-32028, Refused), // … no queue took it
    (-32029, Refused), // … the provider was full, and says so: nothing ran
    (-32030, Refused), // the evaluator: denied
    (-32031, Refused), // … authority not established
    (-32032, Refused), // … the decision could not be recorded
];

/// The `data.reason`s that say *unknown* under a code that is a refusal.
const REASONS: &[&str] = &[
    "cancelled",          // the call lost its authority while it ran: some or all of its work may have been done
    "replayed",           // this credential was served before: the first copy may have run
    "replay_undecidable", // it may have been
];

/// Why the federation edge refuses a request before its door reads it: the `reason` in the body, beside the sentence. A
/// status alone is no refusal, as a proxy answers a bare 403, 413 or 429 too, and may have passed the call on first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeRefusal {
    /// The credential does not parse, or stands beside a bearer.
    CredentialMalformed,
    /// No credential, where one is required.
    CredentialRequired,
    /// The edge does not accept the credential, or there is no edge here.
    CredentialRefused,
    /// The catalogue is not for this caller.
    CatalogueRefused,
}

impl EdgeRefusal {
    const ALL: [Self; 4] = [Self::CredentialMalformed, Self::CredentialRequired, Self::CredentialRefused, Self::CatalogueRefused];

    /// The `reason` in the body.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::CredentialMalformed => "federation_credential_malformed",
            Self::CredentialRequired => "federation_credential_required",
            Self::CredentialRefused => "federation_credential_refused",
            Self::CatalogueRefused => "federation_catalogue_refused",
        }
    }
}

/// What an answer says about the call: under a 200 its JSON-RPC `code` and `data.reason`, else the `reason` in its body.
pub(crate) fn partner_says(status: u16, code: Option<i64>, reason: Option<&str>) -> PartnerSays {
    if status != 200 {
        return if EdgeRefusal::ALL.iter().any(|r| reason == Some(r.code())) { Refused } else { Unknown };
    }
    if reason.is_some_and(|r| REASONS.contains(&r)) {
        return Unknown;
    }
    CODES.iter().find(|(c, _)| Some(*c) == code).map_or(Unknown, |(_, says)| *says)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The codes in a file's code: whole-line comments are left out.
    fn codes_in(text: &str) -> BTreeSet<i64> {
        let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).map(|l| l.replace('_', "") + "\n").collect();
        let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>();
        code.match_indices("-32").map(|(at, _)| digits(&code[at + 1..])).filter(|d| d.len() == 5).map(|d| -d.parse::<i64>().unwrap()).collect()
    }

    fn sources(dir: &std::path::Path, found: &mut BTreeSet<i64>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_str().unwrap();
            if path.is_dir() {
                sources(&path, found);
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") && name != "answer.rs" {
                found.extend(codes_in(&std::fs::read_to_string(&path).unwrap()));
            }
        }
    }

    /// **A code a door can answer is in the table**, or this fails and names it. And the table names no code that is gone.
    #[test]
    fn every_code_of_the_doors_is_in_the_table() {
        assert_eq!(codes_in("// -32999\ncode: -32_998, -32997; -3299 -329960"), [-32998, -32997].into(), "the scan sees a code");
        let mut found = BTreeSet::new();
        sources(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        let listed: BTreeSet<i64> = CODES.iter().map(|(c, _)| *c).collect();
        assert_eq!(listed.len(), CODES.len(), "one row for a code");
        assert_eq!(found.difference(&listed).collect::<Vec<_>>(), Vec::<&i64>::new(), "say in CODES whether the call may have run");
        assert_eq!(listed.difference(&found).collect::<Vec<_>>(), Vec::<&i64>::new(), "no door answers it: take the row out");
    }

    #[test]
    fn what_is_not_listed_is_unknown() {
        for (status, code, reason, says) in [
            (200, Some(-32003), None, Refused),
            (200, Some(-32003), Some("not_admitted"), Refused),
            (200, Some(-32003), Some("cancelled"), Unknown),
            (200, Some(-32003), Some("replayed"), Unknown),
            (200, Some(-32004), Some("replay_undecidable"), Unknown),
            (200, Some(-32603), None, Unknown),
            (200, Some(-32000), None, Unknown),
            (200, Some(-32099), None, Unknown),
            (200, Some(1), None, Unknown),
            (200, None, None, Unknown),
            (200, Some(-32003), Some("already_answered"), Refused),
            (401, None, Some("federation_credential_refused"), Refused),
            (400, None, Some("federation_credential_malformed"), Refused),
            (401, None, None, Unknown),
            (403, None, None, Unknown),
            (413, None, None, Unknown),
            (429, None, None, Unknown),
            (403, None, Some("blocked"), Unknown),
            (500, None, None, Unknown),
            (502, None, None, Unknown),
            (503, None, None, Unknown),
            (504, None, None, Unknown),
            (408, None, None, Unknown),
            (302, None, None, Unknown),
        ] {
            assert_eq!(partner_says(status, code, reason), says, "{status} {code:?} {reason:?}");
        }
    }
}
