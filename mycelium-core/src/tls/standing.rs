//! **What an authority says of the whole fleet, for good**: [`StandingRecord`], a member's removal or who may provide a capability.
//!
//! **It counts because a key that the reader's operator listed signed it** (`GossipConfig::membership_authorities`,
//! `capability_authorities`), and for no other reason. A node's own key says nothing here: it speaks for that node, and it is
//! replaced, retired and certified for a time. An authority's key has no certificate and no rank, so nothing a node or the CA
//! does changes what it signed, and nobody need be there for it to stand. Dropping a key from the list drops all it signed.
//!
//! The record carries the signer's public key, since a list holds only ids, and names its fleet, so that one made for another is
//! refused as that. It is made offline by `mycelium authority`, and any member can carry it into the fleet.
//!
//! **Its file is text a person can read, above the signed block, and the two must agree** ([`StandingRecord::from_text`]): what
//! somebody read before handing it over is what a node takes.

use super::key_file::{self, PairKey};
use crate::node_id::NodeId;
use crate::sig::{self, Domain, Fleet, FleetId, KeyId, PublicKey, Signature, Suite};
use serde::{Deserialize, Serialize};
use std::fmt;

/// The PEM label of a record in a file.
pub const STANDING_LABEL: &str = "MYCELIUM STANDING RECORD";
/// Where policies over a capability are kept: `{prefix}{namespace}/{name}/…` ([`StandingRecord::path`]).
pub const CAPABILITY_POLICY_PREFIX: &str = "sys/capauthz/";
/// The longest encoded record. A longer value is refused unread.
pub const MAX_STANDING_RECORD: usize = 16_384;
/// Keys in a removal, and roles in a policy.
pub const MAX_LISTED: usize = 64;
const MAX_NAME: usize = 256;
const MAX_REASON: usize = 512;

/// `node` is no longer a member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberRemoval {
    pub node: NodeId,
    /// Identity keys it is known to have had: their Ed25519 halves. Each node adds those it knows itself.
    pub keys: Vec<[u8; 32]>,
    /// When it was made, on the clock of the authority's host.
    pub issued_at_ms: u64,
    pub reason: String,
}

/// Who may provide the capability `namespace`/`name`: nodes with one of `required_roles`. **With no role, everybody**: that is
/// how a policy is lifted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityPolicy {
    pub namespace: String,
    pub name: String,
    pub required_roles: Vec<String>,
    /// When it was made. Of two for one capability the later stands.
    pub issued_at_ms: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Statement {
    Removal(MemberRemoval),
    Policy(CapabilityPolicy),
}

impl Statement {
    fn domain(&self) -> &'static Domain<Fleet> {
        match self {
            Statement::Removal(_) => &sig::domain::MEMBERSHIP_REMOVAL,
            Statement::Policy(_) => &sig::domain::CAPABILITY_POLICY,
        }
    }

    fn payload(&self) -> Vec<u8> {
        match self {
            Statement::Removal(r) => crate::serde_fixint::to_vec(r),
            Statement::Policy(p) => crate::serde_fixint::to_vec(p),
        }
        .unwrap_or_default()
    }

    /// What it is about, as a place in the shared store: every record about the same lies below it ([`StandingRecord::path`]).
    pub fn place(&self) -> String {
        match self {
            Statement::Removal(r) => format!("{}{}", crate::signal::kv_ns::MEMBERSHIP_REMOVED, r.node),
            Statement::Policy(p) => format!("{CAPABILITY_POLICY_PREFIX}{}/{}", p.namespace, p.name),
        }
    }

    pub fn issued_at_ms(&self) -> u64 {
        match self {
            Statement::Removal(r) => r.issued_at_ms,
            Statement::Policy(p) => p.issued_at_ms,
        }
    }

    /// Bounded, and with nothing in it that would show a reader something other than it says. A slash would make two capabilities one path.
    fn well_formed(&self) -> Result<(), &'static str> {
        let shown = |s: &str, max: usize| s.len() <= max && !s.chars().any(hides);
        let ok = match self {
            Statement::Removal(r) => r.keys.len() <= MAX_LISTED && shown(&r.reason, MAX_REASON),
            Statement::Policy(p) => {
                [&p.namespace, &p.name].into_iter().chain(&p.required_roles).all(|s| !s.is_empty() && shown(s, MAX_NAME))
                    && ![&p.namespace, &p.name].into_iter().any(|s| s.contains('/'))
                    && p.required_roles.len() <= MAX_LISTED && shown(&p.reason, MAX_REASON)
            }
        };
        ok.then_some(()).ok_or("a name or a reason in it is empty, too long, or holds a slash or a character that does not show")
    }
}

/// A control character, or one that changes how the text around it is shown.
fn hides(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
}

/// A name for a person's eyes: a letter outside ASCII is written as its number, since many look like another.
fn plain(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii() { c.to_string() } else { c.escape_unicode().to_string() }).collect()
}

/// Why a record does not count.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StandingRefused {
    /// Not a record, or one whose parts do not fit each other.
    Malformed(&'static str),
    /// A record in the form Mycelium 2.x wrote.
    MadeBy2x,
    /// It was made for another fleet.
    OtherFleet(FleetId),
    /// The key that signed it is not on the reader's list.
    NotListed(KeyId),
    /// It is dated later than the reader's clock allows, in ms since 1970.
    Ahead(u64),
    Signature(sig::Refusal),
}

impl StandingRefused {
    /// The name it is counted and reported under.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Malformed(_) => "malformed",
            Self::MadeBy2x => "made_by_2x",
            Self::OtherFleet(_) => "other_fleet",
            Self::NotListed(_) => "authority_not_listed",
            Self::Ahead(_) => "dated_ahead",
            Self::Signature(_) => "signature",
        }
    }
}

impl fmt::Display for StandingRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "it is no standing record: {why}"),
            Self::MadeBy2x => write!(f, "it was made by Mycelium 2.x: sign it again with `mycelium authority`"),
            Self::OtherFleet(fleet) => write!(f, "it was made for fleet {fleet}"),
            Self::NotListed(key) => write!(f, "pair:{key} signed it, which this node does not list as an authority for it"),
            Self::Ahead(made) => write!(f, "it is dated {}, which is still to come: set the clock where the authority signs", super::utc(*made)),
            Self::Signature(why) => write!(f, "{why}"),
        }
    }
}
impl std::error::Error for StandingRefused {}

/// A [`Statement`] and the signature of an authority's key pair.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingRecord {
    pub statement: Statement,
    /// The fleet it is for. The signature covers it.
    fleet: [u8; 32],
    /// The signer's public key pair.
    key: Vec<u8>,
    signature: Vec<u8>,
}

impl StandingRecord {
    pub fn sign(key: &PairKey, fleet: FleetId, statement: Statement) -> Result<Self, String> {
        statement.well_formed()?;
        let signature = sig::sign(statement.domain(), fleet, key.secret(), &statement.payload()).map_err(|e| e.to_string())?.to_bytes();
        let record = Self { fleet: *fleet.as_bytes(), key: key.secret().public().as_bytes().to_vec(), signature, statement };
        Self::decode(&record.encode()).map_err(|e| e.to_string())
    }

    /// The bytes stored.
    pub fn encode(&self) -> Vec<u8> {
        crate::serde_fixint::to_vec(self).unwrap_or_default()
    }

    /// Read a record. Says nothing yet about who signed it.
    pub fn decode(bytes: &[u8]) -> Result<Self, StandingRefused> {
        if made_by_2x(bytes) {
            return Err(StandingRefused::MadeBy2x);
        }
        if bytes.len() > MAX_STANDING_RECORD {
            return Err(StandingRefused::Malformed("it is longer than any"));
        }
        let record: Self = crate::serde_fixint::from_slice(bytes).map_err(|_| StandingRefused::Malformed("it does not read as one"))?;
        if record.encode() != bytes || FleetId::from_bytes(record.fleet).is_none() {
            return Err(StandingRefused::Malformed("it does not read as one"));
        }
        record.statement.well_formed().map_err(StandingRefused::Malformed)?;
        Ok(record)
    }

    /// Where it is stored: below the [place](Statement::place) it is about, under its own digest. So nobody can know the key before
    /// the record is made and occupy it, and two records, or two authorities, never stand in each other's way.
    pub fn path(&self) -> String {
        format!("{}/{}", self.statement.place(), super::sha256(&self.encode()).iter().map(|b| format!("{b:02x}")).collect::<String>())
    }

    /// The id of the key it says signed it.
    pub fn signer(&self) -> Result<KeyId, StandingRefused> {
        self.public().map(|k| *k.id())
    }

    fn public(&self) -> Result<PublicKey, StandingRefused> {
        PublicKey::from_bytes(Suite::Pair, &self.key).map_err(|_| StandingRefused::Malformed("the key in it is no key pair"))
    }

    /// Whether it names `fleet`, and as its signer one of `authorities`. **Costs no signature**, and proves nothing: it is there to
    /// refuse at once what cannot count.
    pub fn names(&self, fleet: FleetId, authorities: &[KeyId]) -> Result<(), StandingRefused> {
        if let Some(theirs) = FleetId::from_bytes(self.fleet).filter(|f| *f != fleet) {
            return Err(StandingRefused::OtherFleet(theirs));
        }
        let signer = KeyId::of_bytes(Suite::Pair, &self.key);
        if authorities.contains(&signer) { Ok(()) } else { Err(StandingRefused::NotListed(signer)) }
    }

    /// Whether it counts for a node of `fleet` that lists `authorities` for this kind of statement.
    pub fn check(&self, fleet: FleetId, authorities: &[KeyId]) -> Result<(), StandingRefused> {
        self.names(fleet, authorities)?;
        let key = self.public()?;
        let signature = Signature::from_bytes(&self.signature).map_err(StandingRefused::Signature)?;
        sig::verify(self.statement.domain(), fleet, std::slice::from_ref(&key), &self.statement.payload(), &signature).map(drop).map_err(StandingRefused::Signature)
    }

    /// The file: what it says, for a person, and then the record.
    pub fn to_text(&self) -> String {
        let mut out = self.said();
        out.push('\n');
        key_file::push_block(&mut out, STANDING_LABEL, &self.encode());
        out
    }

    /// The record in such a file. **Refused where the text above it is not what the record says**, to the letter; only the end of a
    /// line may differ, as between systems.
    pub fn from_text(text: &str) -> Result<Self, StandingRefused> {
        let blocks = key_file::blocks(text).map_err(|_| StandingRefused::Malformed("its block cannot be read"))?;
        let record = match blocks.as_slice() {
            [(STANDING_LABEL, body)] => Self::decode(body)?,
            [] if made_by_2x(text.trim_start().as_bytes()) => return Err(StandingRefused::MadeBy2x),
            _ => return Err(StandingRefused::Malformed("the file does not hold one `MYCELIUM STANDING RECORD` block and nothing else")),
        };
        if text.lines().ne(record.to_text().lines()) {
            return Err(StandingRefused::Malformed("the text in the file is not what the signed record below it says"));
        }
        Ok(record)
    }

    fn said(&self) -> String {
        let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (fleet, by) = (hex(&self.fleet), self.signer().map_or_else(|_| "(no key)".into(), |k| format!("pair:{k}")));
        let made = super::utc(self.statement.issued_at_ms());
        match &self.statement {
            Statement::Removal(r) => {
                let keys = if r.keys.is_empty() { "  (none named)\n".into() } else { r.keys.iter().map(|k| format!("  {}\n", hex(k))).collect::<String>() };
                format!(
                    "{} is removed from the fleet\nfleet: {fleet}\nreason: {}\nmade: {made}\nby: {by}\nkeys refused with it:\n{keys}\
                     This cannot be undone: the name never joins this fleet again, and the machine comes back only under another.\n",
                    r.node, r.reason
                )
            }
            Statement::Policy(p) => {
                let who = if p.required_roles.is_empty() {
                    "any member may provide it: this lifts an earlier policy".into()
                } else {
                    format!("only members with one of these roles may provide it: {}", p.required_roles.iter().map(|r| plain(r)).collect::<Vec<_>>().join(", "))
                };
                format!("capability {}/{}: {who}\nfleet: {fleet}\nreason: {}\nmade: {made}\nby: {by}\n", plain(&p.namespace), plain(&p.name), p.reason)
            }
        }
    }
}

/// The forms of 2.x: a removal was a JSON object, a signed policy began with these letters.
fn made_by_2x(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"MCAZS2") {
        return true;
    }
    let mut dense = bytes.iter().filter(|b| !b.is_ascii_whitespace());
    b"{\"removal\":".iter().all(|b| dense.next() == Some(b))
}

/// Read an authority as the configuration names it: `pair:` and the key's id.
pub fn parse_authority(text: &str) -> Result<KeyId, String> {
    const MAKE: &str = "make a key with `mycelium authority keygen`, which prints the line";
    let hex = text.strip_prefix("pair:").ok_or_else(|| match text.split_once(':') {
        Some(("member", node)) => format!("`{text}`: a node's own key is no authority over the fleet, since it is replaced and its certificate ends. For {node} too, {MAKE}"),
        Some(("ed25519", _)) => format!("`{text}`: an authority signs with a key pair, and this is one key: {MAKE}"),
        _ => format!("`{text}` names no authority. It is `pair:` and 64 hex digits: {MAKE}"),
    })?;
    KeyId::from_hex(hex).ok_or_else(|| format!("`{text}`: after `pair:` come 64 lower-case hex digits: {MAKE}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use zeroize::Zeroizing;

    fn key(seed: u8) -> PairKey {
        PairKey::from_seeds(SigningKey::from_bytes(&[seed; 32]), Zeroizing::new([seed; 32])).unwrap()
    }
    fn fleet(id: u8) -> FleetId {
        FleetId::from_bytes([id; 32]).unwrap()
    }
    fn id(seed: u8) -> KeyId {
        *key(seed).secret().public().id()
    }
    fn removal() -> Statement {
        Statement::Removal(MemberRemoval { node: "10.0.0.9:7000".parse().unwrap(), keys: vec![[7; 32]], issued_at_ms: 1_798_000_000_000, reason: "its disk was sold".into() })
    }
    fn policy(name: &str, roles: &[&str]) -> Statement {
        Statement::Policy(CapabilityPolicy {
            namespace: "grid".into(), name: name.into(), required_roles: roles.iter().map(|r| r.to_string()).collect(),
            issued_at_ms: 1_798_000_000_000, reason: "agreed on 3 May".into(),
        })
    }
    fn signed(s: Statement) -> StandingRecord {
        StandingRecord::sign(&key(1), fleet(1), s).unwrap()
    }

    /// A record counts under a listed key, for its fleet, as the statement it is; each other reader refuses it by name.
    #[test]
    fn a_record_counts_for_a_listed_key_and_its_own_fleet_alone() {
        for statement in [removal(), policy("forecast", &["operator"]), policy("forecast", &[])] {
            let r = signed(statement);
            assert_eq!(r.check(fleet(1), &[id(9), id(1)]), Ok(()));
            assert_eq!(r.check(fleet(1), &[]), Err(StandingRefused::NotListed(id(1))));
            assert_eq!(r.check(fleet(1), &[id(2)]), Err(StandingRefused::NotListed(id(1))));
            assert_eq!(r.check(fleet(2), &[id(1)]), Err(StandingRefused::OtherFleet(fleet(1))));
            // Said to be for the reader's fleet, or by a listed key: the signature says otherwise.
            let mut moved = r.clone();
            moved.fleet = [2; 32];
            assert!(matches!(moved.check(fleet(2), &[id(1)]), Err(StandingRefused::Signature(_))));
            let mut taken = r.clone();
            taken.key = key(2).secret().public().as_bytes().to_vec();
            assert!(matches!(taken.check(fleet(1), &[id(2)]), Err(StandingRefused::Signature(_))));
            assert_eq!(StandingRecord::decode(&r.encode()), Ok(r));
        }
    }

    /// Any part changed: it does not read, or does not count. Every byte of the statement, and some of the key and the signature.
    #[test]
    fn a_changed_byte_is_never_taken() {
        let bytes = signed(policy("forecast", &["operator"])).encode();
        for at in (0..160).chain((160..bytes.len()).step_by(97)) {
            let mut b = bytes.clone();
            b[at] ^= 1;
            assert!(StandingRecord::decode(&b).map_or(true, |r| r.check(fleet(1), &[id(1)]).is_err()), "byte {at}");
        }
    }

    /// One statement's signature is not the other's.
    #[test]
    fn a_removals_signature_is_no_policys() {
        let mut r = signed(removal());
        r.statement = policy("forecast", &["operator"]);
        assert!(matches!(r.check(fleet(1), &[id(1)]), Err(StandingRefused::Signature(_))));
    }

    /// The file reads back and says what the record says. It is refused where a person was shown something else: one letter,
    /// white space, a line more or less.
    #[test]
    fn the_text_of_a_file_is_what_its_record_says() {
        let r = signed(removal());
        let text = r.to_text();
        assert!(text.starts_with("10.0.0.9:7000 is removed from the fleet\n") && text.contains("This cannot be undone") && text.contains(&format!("by: pair:{}", id(1))), "{text}");
        assert_eq!(StandingRecord::from_text(&text), Ok(r.clone()));
        assert_eq!(StandingRecord::from_text(&text.replace('\n', "\r\n")), Ok(r));
        for (from, to) in [
            ("10.0.0.9:7000 is", "10.0.0.8:7000 is"), ("disk", "desk"), ("cannot be undone", "can be undone"),
            ("its disk", "its  disk"), ("its disk", "its\u{a0}disk"), ("reason: ", " reason: "), ("was sold\n", "was sold \n"),
            ("reason:", "\nreason:"), ("reason: its disk was sold\n", ""), ("10.0.0.9:7000 is", "a line before\n10.0.0.9:7000 is"),
        ] {
            let changed = text.replacen(from, to, 1);
            assert_ne!(changed, text, "{to:?}");
            assert!(matches!(StandingRecord::from_text(&changed), Err(StandingRefused::Malformed(why)) if why.contains("not what")), "{to:?}");
        }
        let block = &text[text.find("-----BEGIN").unwrap()..];
        assert!(StandingRecord::from_text(block).is_err(), "the block alone");
        assert!(StandingRecord::from_text(&format!("{text}{block}")).is_err(), "two");
        let open = signed(policy("forecast", &[])).to_text();
        assert!(open.starts_with("capability grid/forecast: any member may provide it"), "{open}");
    }

    /// **Two names that look alike do not read alike.** A letter outside ASCII is shown as its number, in a capability's name and a
    /// role's; a node's name is an address and has none. A text with another character that looks the same is refused.
    #[test]
    fn a_look_alike_letter_is_shown_as_what_it_is() {
        let text = signed(removal()).to_text();
        // A Bengali zero, a full-width nine.
        for shown in ["1\u{9e6}.0.0.9:7000", "10.0.0.\u{ff19}:7000"] {
            assert!(StandingRecord::from_text(&text.replacen("10.0.0.9:7000", shown, 1)).is_err(), "{shown}");
        }
        // The `o` is Cyrillic, in both.
        let r = signed(policy("f\u{43e}recast", &["\u{43e}perator"]));
        let text = r.to_text();
        assert!(text.contains("grid/f\\u{43e}recast") && text.contains(": \\u{43e}perator\n"), "{text}");
        assert_eq!(StandingRecord::from_text(&text), Ok(r));
        for shown in ["forecast", "f\u{43e}recast"] {
            assert!(StandingRecord::from_text(&text.replacen("f\\u{43e}recast", shown, 1)).is_err(), "{shown}");
        }
        // A reason is somebody's own words, and is shown as they are.
        let Statement::Removal(mut said) = removal() else { unreachable!() };
        said.reason = "Größe ändern".into();
        assert!(signed(Statement::Removal(said)).to_text().contains("reason: Größe ändern\n"));
    }

    /// A name or a reason cannot write lines of its own into what a person reads.
    #[test]
    fn nothing_in_a_statement_hides_or_adds_a_line() {
        for bad in ["a\nmade: never", "a\u{202E}b", "a\u{200B}b", "\u{7f}"] {
            let mut s = removal();
            let Statement::Removal(r) = &mut s else { unreachable!() };
            r.reason = bad.into();
            assert!(StandingRecord::sign(&key(1), fleet(1), s).is_err(), "{bad:?}");
            assert!(StandingRecord::sign(&key(1), fleet(1), policy("forecast", &[bad])).is_err(), "{bad:?}");
        }
        assert!(StandingRecord::sign(&key(1), fleet(1), policy("forecast", &[""])).is_err());
    }

    /// What 2.x wrote is named, in the store and in a file.
    #[test]
    fn a_2x_record_is_refused_as_that() {
        let json = "{ \"removal\": {\"authority\":\"operator:ops\",\"node\":\"10.0.0.9:7000\"},\"signature\":[1,2]}";
        assert_eq!(StandingRecord::decode(json.as_bytes()), Err(StandingRefused::MadeBy2x));
        assert_eq!(StandingRecord::from_text(json), Err(StandingRefused::MadeBy2x));
        assert_eq!(StandingRecord::decode(b"MCAZS2\x01\x02"), Err(StandingRefused::MadeBy2x));
        assert!(matches!(StandingRecord::decode(b"x"), Err(StandingRefused::Malformed(_))));
    }

    #[test]
    fn an_authority_is_a_pair_and_nothing_else() {
        assert_eq!(parse_authority(&format!("pair:{}", id(1))), Ok(id(1)));
        for (text, says) in [
            ("member:10.0.0.9:7000", "a node's own key is no authority"),
            ("ed25519:00", "an authority signs with a key pair"),
            ("operator:ops", "names no authority"),
            ("pair:00", "64 lower-case hex digits"),
        ] {
            let why = parse_authority(text).unwrap_err();
            assert!(why.contains(says) && why.contains("mycelium authority keygen"), "{why}");
        }
        assert!(parse_authority(&format!("pair:{}", id(1).to_string().to_uppercase())).is_err());
    }
}
