//! What a store advertises: [`Claim`] as a capability, `{namespace}/{name}.{life}.store`.
//!
//! One name for every state, so that a reader asks for the state and not for a name that says it. **The name has the term of
//! the store's present life** (`opening` while it reads its log). A key of its own for each life: under one key an earlier
//! life's entry, stamped by a clock that was ahead, would win against all that the present one writes. Each field is an attribute
//! of its own, so an operator can read them with any tool that shows capabilities.

use super::claim::{Claim, Knows, Stand};
use crate::NodeId;
use crate::capability::{CapValue, Capability};
use crate::item_ledger::{ItemId, Term};

/// The end of the advertised name. A name with this end is [reserved](crate::capability::reserved_capability).
pub const SUFFIX: &str = ".store";

/// The attribute with the state, and what it says of a store that serves.
const STATE: &str = "state";
const SERVING: &str = "serving";

/// In the place of the term while there is none yet.
const OPENING: &str = "opening";

/// The capability name that the store `name` advertises in its life `term`.
pub fn name_of(name: &str, term: Option<Term>) -> String {
    format!("{name}.{}{SUFFIX}", term.and_then(term_text).unwrap_or_else(|| OPENING.into()))
}

/// `advertised` is the name of some life of the store `name`.
pub fn is_of(name: &str, advertised: &str) -> bool {
    let life = advertised.strip_prefix(name).and_then(|rest| rest.strip_prefix('.')).and_then(|rest| rest.strip_suffix(SUFFIX));
    life.is_some_and(|life| life == OPENING || term(life).is_some())
}

/// More of these in one claim are not believed: a store names a few.
const MOST_KNOWN: usize = 16;

/// `cap` is a store's advertisement that says it serves.
pub fn serves(cap: &Capability) -> bool {
    matches!(cap.attributes.get(STATE), Some(CapValue::Text(s)) if &**s == SERVING)
}

fn word(stand: Stand) -> &'static str {
    match stand {
        Stand::Opening => "opening",
        Stand::Candidate => "candidate",
        Stand::Filling => "filling",
        Stand::Serving => SERVING,
        Stand::Mirror => "mirror",
    }
}

fn stand(word: &str) -> Option<Stand> {
    [Stand::Opening, Stand::Candidate, Stand::Filling, Stand::Serving, Stand::Mirror].into_iter().find(|s| self::word(*s) == word)
}

/// A term crosses as the first id of it.
fn term_text(term: Term) -> Option<String> {
    ItemId::new(term, 0).map(|id| id.to_string())
}

fn term(text: &str) -> Option<Term> {
    text.parse::<ItemId>().ok().filter(|id| id.counter() == 0).map(ItemId::term)
}

impl Claim {
    /// This claim as the advertisement of the store `name` in `namespace`.
    pub fn to_capability(&self, namespace: &str, name: &str) -> Capability {
        let text = |s: String| CapValue::Text(s.into());
        let mut cap = Capability::new(namespace, name_of(name, self.term))
            .with(STATE, CapValue::Text(word(self.stand).into()))
            .with("configured", CapValue::Bool(self.configured))
            .with("logged", CapValue::Bool(self.logged))
            .with("accepts", CapValue::Bool(self.accepts))
            .with("empty", CapValue::Bool(self.empty))
            .with("whole", CapValue::Bool(self.whole))
            .with("held", CapValue::Integer(i64::try_from(self.held).unwrap_or(i64::MAX)))
            .with("digest", text(format!("{:032x}", self.digest)));
        let some = [
            ("term", self.term.and_then(term_text)),
            ("newest", self.newest.map(|id| id.to_string())),
            ("follows", self.follows.as_ref().map(NodeId::to_string)),
            ("ended", self.ended.and_then(term_text)),
            ("upcoming", self.upcoming.map(|id| id.to_string())),
        ];
        for (name, value) in some {
            if let Some(value) = value {
                cap = cap.with(name, text(value));
            }
        }
        if !self.knows.is_empty() {
            let one = |k: &Knows| format!("{} {} {}", k.node, k.term.and_then(term_text).unwrap_or_else(|| "-".into()), if k.before { "before" } else { "-" });
            cap = cap.with("knows", text(self.knows.iter().map(one).collect::<Vec<_>>().join("; ")));
        }
        cap
    }

    /// Read back what the store `name` advertised. `None` if any part of it is missing or is not what this version writes: such
    /// a node is not seen at all, rather than seen as something that it did not say.
    pub fn from_capability(name: &str, cap: &Capability) -> Option<Claim> {
        let text = |name: &str| match cap.attributes.get(name) {
            None => Some(None),
            Some(CapValue::Text(s)) => Some(Some(&**s)),
            Some(_) => None,
        };
        let yes = |name: &str| if let Some(CapValue::Bool(b)) = cap.attributes.get(name) { Some(*b) } else { None };
        let id = |name: &str| match text(name)? {
            None => Some(None),
            Some(s) => s.parse::<ItemId>().ok().map(Some),
        };
        let life = |name: &str| match text(name)? {
            None => Some(None),
            Some(s) => term(s).map(Some),
        };
        let digest = text("digest")??;
        if digest.len() != 32 || !digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let mut knows = Vec::new();
        for one in text("knows")?.into_iter().flat_map(|s| s.split("; ")) {
            let mut parts = one.split(' ');
            let (node, known, before, None) = (parts.next()?, parts.next()?, parts.next()?, parts.next()) else { return None };
            let before = match before {
                "before" => true,
                "-" => false,
                _ => return None,
            };
            knows.push(Knows { node: node.parse().ok()?, term: if known == "-" { None } else { Some(term(known)?) }, before });
        }
        let claim = Claim {
            stand: stand(text(STATE)??)?,
            term: life("term")?,
            configured: yes("configured")?,
            logged: yes("logged")?,
            accepts: yes("accepts")?,
            empty: yes("empty")?,
            held: if let Some(CapValue::Integer(n)) = cap.attributes.get("held") { u64::try_from(*n).ok()? } else { return None },
            newest: id("newest")?,
            digest: u128::from_str_radix(digest, 16).ok()?,
            follows: match text("follows")? {
                None => None,
                Some(s) => Some(s.parse().ok()?),
            },
            ended: life("ended")?,
            upcoming: id("upcoming")?,
            whole: yes("whole")?,
            knows: (knows.len() <= MOST_KNOWN).then_some(knows)?,
        };
        (*cap.name == *name_of(name, claim.term)).then_some(claim)
    }
}
