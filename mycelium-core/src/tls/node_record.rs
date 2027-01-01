//! **A node's certificate record**: the certificate the fleet's CA issued it, and the CA's **endorsement** of the node's
//! key pair. It is what `sys/identity-cert/{node}/{key}` holds, what goes first on each connection a node makes, and what
//! a revocation carries.
//!
//! ```text
//! certificate (DER, at most 4096 bytes) || ML-DSA-65 key (1952) || signature (3382)
//! ```
//!
//! The signature is the CA's pair (`ca/key-endorsement`, `docs/reference/signatures.md`) over
//! `SHA-256(certificate) || ML-DSA-65 key`. The certificate is Ed25519 alone, so it says nothing about the node's second
//! key that a forger of Ed25519 could not also say; the endorsement does, and the CA's own ML-DSA-65 key is in the CA
//! certificate an operator placed by hand.
//!
//! **A certificate with no valid endorsement is good for the TLS handshake and for nothing else.** [`NodeRecord::parse`]
//! and [`NodeTls::verify_node_record`](super::NodeTls::verify_node_record) are the one reader: the connection, the fold
//! that gives keys their standing, and a start all read a record through them.

use super::{cert_identity, der_tlv, sha256, CertIdentity};
use crate::sig::{self, domain::CA_KEY_ENDORSEMENT, FleetId, PublicKey, SecretKey, Signature, Suite};

const ML_DSA_65_KEY: usize = 1952;
/// Suite, hint, Ed25519 signature, ML-DSA-65 signature.
const PAIR_SIGNATURE: usize = 1 + 8 + 64 + 3309;
/// The bytes after the certificate.
const ENDORSEMENT: usize = ML_DSA_65_KEY + PAIR_SIGNATURE;
/// The largest certificate a record may hold. One this tree issues is under 400 bytes.
const MAX_CERTIFICATE: usize = 4096;
/// The largest record. A longer value is refused unread.
pub const MAX_NODE_RECORD: usize = MAX_CERTIFICATE + ENDORSEMENT;
/// The PEM label of the endorsement in a certificate file, after the `CERTIFICATE` block.
pub const ENDORSEMENT_LABEL: &str = "MYCELIUM KEY ENDORSEMENT";

/// Why a node's certificate record is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NodeRecordError {
    /// Longer than [`MAX_NODE_RECORD`].
    TooLong,
    /// A certificate and nothing after it.
    NoEndorsement,
    /// Neither of these two parts, whole.
    Malformed,
    /// The certificate does not say when its key was first certified, or says a time after its own issue.
    NoFirstIssue,
    /// The certificate does not chain to a CA this node trusts, or is not valid now.
    Chain,
    /// The endorsement is not the CA's, of this certificate and this key.
    Endorsement,
}

impl NodeRecordError {
    /// The reason as a counter names it.
    pub const fn code(self) -> &'static str {
        match self {
            Self::TooLong => "too_long",
            Self::NoEndorsement => "no_endorsement",
            Self::Malformed => "malformed",
            Self::NoFirstIssue => "no_first_issue",
            Self::Chain => "chain",
            Self::Endorsement => "endorsement",
        }
    }
}

impl std::fmt::Display for NodeRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLong => "it is longer than any certificate record",
            Self::NoEndorsement => "it holds no endorsement of the node's key by the fleet's CA (a `MYCELIUM KEY ENDORSEMENT` block in a file)",
            Self::Malformed => "it is not a certificate and the CA's endorsement of its key",
            Self::NoFirstIssue => "it does not say when its key was first certified (extension 1.3.6.1.4.1.67762.3.1)",
            Self::Chain => "it was not issued by a CA this node trusts, or it is not valid now",
            Self::Endorsement => "its endorsement is not the fleet CA's, of this certificate and this key",
        })
    }
}
impl std::error::Error for NodeRecordError {}

/// A record taken apart, and nothing in it checked yet.
#[derive(Clone, Debug)]
pub struct NodeRecord<'a> {
    /// The certificate, DER.
    pub cert: &'a [u8],
    /// What the certificate says of whose key it is.
    pub identity: CertIdentity,
    /// When the CA first certified this key for this node, ms: the key's rank among the node's keys.
    pub first_issued_ms: u64,
    ml_dsa: &'a [u8],
    signature: &'a [u8],
}

impl<'a> NodeRecord<'a> {
    /// Take a record apart. No signature is checked: see [`NodeTls::verify_node_record`](super::NodeTls::verify_node_record).
    pub fn parse(bytes: &'a [u8]) -> Result<Self, NodeRecordError> {
        use NodeRecordError as E;
        if bytes.len() > MAX_NODE_RECORD {
            return Err(E::TooLong);
        }
        let (tag, _, rest) = der_tlv(bytes).ok_or(E::Malformed)?;
        if tag != 0x30 {
            return Err(E::Malformed);
        }
        let (cert, rest) = bytes.split_at(bytes.len() - rest.len());
        let identity = cert_identity(cert).ok_or(E::Malformed)?;
        if rest.is_empty() {
            return Err(E::NoEndorsement);
        }
        if rest.len() != ENDORSEMENT || cert.len() > MAX_CERTIFICATE {
            return Err(E::Malformed);
        }
        let first_issued_ms = identity.first_issued_ms.ok_or(E::NoFirstIssue)?;
        let (ml_dsa, signature) = rest.split_at(ML_DSA_65_KEY);
        Ok(Self { cert, identity, first_issued_ms, ml_dsa, signature })
    }

    /// The node's public key, both halves, as the record states it. `None` when the bytes are no key.
    pub fn pair(&self) -> Option<PublicKey> {
        PublicKey::from_bytes(Suite::Pair, &[&self.identity.key[..], self.ml_dsa].concat()).ok()
    }

    /// Whether the endorsement is `ca`'s: what [`NodeTls::verify_node_record`](super::NodeTls::verify_node_record) checks
    /// after the chain, for a tool that holds the CA's certificate and is no node.
    pub fn check_endorsement(&self, ca: &super::FleetProfile) -> Result<(), NodeRecordError> {
        if self.endorsed_by(ca.fleet, std::slice::from_ref(&ca.key)) { Ok(()) } else { Err(NodeRecordError::Endorsement) }
    }

    /// Whether the endorsement is one of `cas`', in `fleet`. Counted by the envelope when it is not.
    pub(super) fn endorsed_by(&self, fleet: FleetId, cas: &[PublicKey]) -> bool {
        Signature::from_bytes(self.signature)
            .is_ok_and(|s| sig::verify(&CA_KEY_ENDORSEMENT, fleet, cas, &endorsed_bytes(self.cert, self.ml_dsa), &s).is_ok())
    }
}

/// The record of `cert`, endorsed with the CA key in the key file `ca_key`: a test's, for a certificate no issuing function
/// would make.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn endorse_for_test(ca_key: &[u8], fleet: FleetId, cert: &[u8], node: &PublicKey) -> Vec<u8> {
    let ca = super::key_file::PairKey::parse(ca_key).expect("the CA's key file");
    endorse(ca.secret(), fleet, cert, node).expect("an endorsement")
}

fn endorsed_bytes(cert: &[u8], ml_dsa: &[u8]) -> Vec<u8> {
    [&sha256(cert)[..], ml_dsa].concat()
}

/// The record of `cert`, the certificate of `node`'s Ed25519 half: `ca` endorses it and `node`'s ML-DSA-65 half.
pub(crate) fn endorse(ca: &SecretKey, fleet: FleetId, cert: &[u8], node: &PublicKey) -> Result<Vec<u8>, String> {
    if node.suite() != Suite::Pair || cert_identity(cert).is_none_or(|id| id.key != node.as_bytes()[..32]) {
        return Err("the certificate is not of the key to endorse".into());
    }
    let ml_dsa = &node.as_bytes()[32..];
    let signature = sig::sign(&CA_KEY_ENDORSEMENT, fleet, ca, &endorsed_bytes(cert, ml_dsa)).map_err(|e| e.to_string())?;
    Ok([cert, ml_dsa, &signature.to_bytes()].concat())
}

/// A certificate file's text: the certificate, then the endorsement in a block of its own, which TLS tools pass over.
pub fn to_pem(record: &[u8]) -> Result<String, NodeRecordError> {
    let r = NodeRecord::parse(record)?;
    let mut out = zeroize::Zeroizing::new(String::new());
    super::key_file::push_block(&mut out, "CERTIFICATE", r.cert);
    super::key_file::push_block(&mut out, ENDORSEMENT_LABEL, &record[r.cert.len()..]);
    Ok(out.to_string())
}

/// The record a certificate file holds: its first certificate, and its endorsement. A file with no endorsement gives the
/// certificate alone, which [`NodeRecord::parse`] refuses by that name.
pub fn from_pem(text: &str) -> Result<Vec<u8>, String> {
    let blocks = super::key_file::blocks(text).map_err(|e| e.to_string())?;
    let of = |label: &str| blocks.iter().filter(|(l, _)| *l == label).map(|(_, b)| b.as_slice()).collect::<Vec<_>>();
    let cert = *of("CERTIFICATE").first().ok_or("it contains no certificate")?;
    match of(ENDORSEMENT_LABEL).as_slice() {
        [] => Ok(cert.to_vec()),
        [one] => Ok([cert, one].concat()),
        _ => Err(format!("it holds more than one `{ENDORSEMENT_LABEL}` block")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{imp, key_file::PairKey, IssuedAt, MemberCheck, NodeTls};
    use super::*;
    use crate::{config::TlsConfig, node_id::NodeId};
    use ed25519_dalek::SigningKey;

    fn pair(seed: u8) -> PairKey {
        PairKey::from_seeds(SigningKey::from_bytes(&[seed; 32]), [seed; 32].into()).unwrap()
    }

    fn id() -> NodeId {
        NodeId::new("127.0.0.1", 9000).unwrap()
    }

    /// A node over a CA of its own, and that CA.
    fn node(tag: &str) -> (NodeTls, imp::CaKey, Vec<u8>) {
        let dir = std::env::temp_dir().join(format!("myc-node-record-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = TlsConfig { auto_cert_dir: dir.clone(), ..TlsConfig::default() };
        let tls = super::super::load_or_generate(&cfg, &id(), Default::default(), Default::default()).unwrap();
        let (cert, key) = imp::load_or_create_ca(&cfg).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (tls, key, cert.as_ref().to_vec())
    }

    fn verdict(tls: &NodeTls, record: &[u8]) -> Result<(), NodeRecordError> {
        NodeRecord::parse(record).and_then(|r| tls.verify_node_record(&r).1)
    }

    /// Each part of a record is needed, whole, and is the CA's word on exactly this certificate and this key.
    #[test]
    fn a_record_is_refused_by_name_when_any_part_is_not_the_cas() {
        use NodeRecordError as E;
        let (tls, ca, ca_cert) = node("parts");
        let (_, other_ca, _) = node("parts-other");
        let made = |key: &PairKey, at: IssuedAt| imp::node_record_under(&id(), key.secret().public(), &ca_cert, &ca, at).unwrap();
        let record = made(&pair(7), crate::sim_seam::wall_now_ms().into());
        let cert = NodeRecord::parse(&record).unwrap().cert.to_vec();
        assert_eq!(verdict(&tls, &record), Ok(()), "plant");
        assert_eq!(verdict(&tls, &tls.node_record()), Ok(()), "plant: the node's own");

        let tail = &record[cert.len()..];
        let joined = |cert: &[u8], tail: &[u8]| [cert, tail].concat();
        let flipped = |at: usize| { let mut r = record.clone(); r[at] ^= 1; r };
        let end = record.len();
        let own = NodeRecord::parse(&record).unwrap().pair().unwrap();
        let another = made(&pair(8), crate::sim_seam::wall_now_ms().into());
        let another = &another[cert.len()..];
        let undated = {
            let c = imp::generate_node_cert(&id(), pair(7).ed25519(), &(rustls::pki_types::CertificateDer::from(ca_cert.clone()), imp::CaKey::new(PairKey::parse(ca.pair.to_pem().unwrap().as_bytes()).unwrap()).unwrap()), IssuedAt { first: crate::sim_seam::wall_now_ms() + 1_000, now: crate::sim_seam::wall_now_ms() }).unwrap();
            endorse(ca.pair.secret(), tls.fleet(), &c, &own).unwrap()
        };
        for (what, bytes, want) in [
            ("the certificate alone", cert.clone(), E::NoEndorsement),
            ("one byte short", record[..end - 1].to_vec(), E::Malformed),
            ("one byte more", joined(&record, &[0]), E::Malformed),
            ("half the endorsement", joined(&cert, &tail[..ML_DSA_65_KEY]), E::Malformed),
            ("nothing", vec![], E::Malformed),
            ("no certificate", tail.to_vec(), E::Malformed),
            ("longer than any", vec![0x30; MAX_NODE_RECORD + 1], E::TooLong),
            ("a first issue after its own", undated, E::NoFirstIssue),
            ("another ML-DSA-65 key", flipped(cert.len() + 9), E::Endorsement),
            ("the Ed25519 half of the endorsement changed", flipped(cert.len() + ML_DSA_65_KEY + 12), E::Endorsement),
            ("the ML-DSA-65 half of the endorsement changed", flipped(end - 100), E::Endorsement),
            ("another key's endorsement", joined(&cert, another), E::Endorsement),
            ("another certificate of the key", joined(NodeRecord::parse(&made(&pair(7), (crate::sim_seam::wall_now_ms() - 6).into())).unwrap().cert, tail), E::Endorsement),
            ("another CA's endorsement", endorse(other_ca.pair.secret(), tls.fleet(), &cert, &own).unwrap(), E::Endorsement),
            ("an endorsement for another fleet", endorse(ca.pair.secret(), crate::sig::FleetId::from_bytes([9; 32]).unwrap(), &cert, &own).unwrap(), E::Endorsement),
        ] {
            assert_eq!(verdict(&tls, &bytes), Err(want), "{what}");
        }
        assert!(endorse(ca.pair.secret(), tls.fleet(), &cert, pair(8).secret().public()).is_err(), "never of a key the certificate is not for");
    }

    /// What a record costs, against the certificate alone: its bytes on the wire, and one check of each part. Printed, not
    /// asserted; the figures are dated in `docs/operations/cert-rotation.md`.
    #[test]
    #[ignore = "a measurement: cargo test --release -p mycelium-core --lib --features tls what_a_record_costs -- --ignored --nocapture"]
    fn what_a_record_costs() {
        let (tls, ca, ca_cert) = node("cost");
        let record = tls.node_record();
        let read = NodeRecord::parse(&record).unwrap();
        let frame = |value: &[u8]| {
            let key = format!("sys/identity-cert/{}/{}", id(), "0".repeat(64));
            let u = crate::framing::make_gossip_update_stamped(&id(), 1, key.into(), value.to_vec().into(), false, 1);
            crate::codec::wire_to_bytes(&crate::framing::WireMessage::Data(u)).len()
        };
        let each = |what: &str, f: &dyn Fn()| {
            let mut took: Vec<_> = (0..2_000).map(|_| { let t = std::time::Instant::now(); f(); t.elapsed() }).collect();
            took.sort();
            println!("{what}: p50 {:?}, p99 {:?}", took[1_000], took[1_980]);
        };
        println!("certificate {} bytes, record {}, first frame {} (with the certificate alone {})", read.cert.len(), record.len(), frame(&record), frame(read.cert));
        each("chain alone", &|| assert!(tls.verify_member_cert(read.cert)));
        each("whole record", &|| assert!(NodeRecord::parse(&record).is_ok_and(|r| tls.verify_node_record(&r).1.is_ok())));
        each("endorse", &|| drop(imp::node_record_under(&id(), pair(7).secret().public(), &ca_cert, &ca, crate::sim_seam::wall_now_ms().into()).unwrap()));
    }

    /// With two roots, a certificate counts by the endorsement of the CA that **issued** it, not of the other.
    #[test]
    fn an_endorsement_is_the_issuing_cas() {
        let (tls, ca, ca_cert) = node("issuer");
        let next = imp::generate_ca_at_generation_for_test(tls.fleet(), 1);
        let chain = |_: &[u8]| tls.cert_verifier.load_full().chain.clone();
        let both = MemberCheck::new(chain(&ca_cert), &[ca_cert.clone(), next.0.as_ref().to_vec()]);
        let record = imp::node_record_under(&id(), pair(7).secret().public(), &ca_cert, &ca, crate::sim_seam::wall_now_ms().into()).unwrap();
        let cert = NodeRecord::parse(&record).unwrap().cert.to_vec();
        assert_eq!(both.record(&NodeRecord::parse(&record).unwrap(), tls.fleet(), crate::sim_seam::wall_now_ms()), Ok(()));
        let by_next = endorse(next.1.pair.secret(), tls.fleet(), &cert, pair(7).secret().public()).unwrap();
        assert_eq!(both.record(&NodeRecord::parse(&by_next).unwrap(), tls.fleet(), crate::sim_seam::wall_now_ms()), Err(NodeRecordError::Endorsement));
    }

    /// **What was found of an endorsement holds for the keys it was found under and no others**, a refusal as well: a CA key
    /// trusted later is tried, and one no longer trusted endorses nothing. Another fleet's finding is not used either.
    #[test]
    fn a_known_endorsement_is_bound_to_the_keys_it_was_tried_against() {
        let (tls, ca, ca_cert) = node("known");
        let record = imp::node_record_under(&id(), pair(7).secret().public(), &ca_cert, &ca, crate::sim_seam::wall_now_ms().into()).unwrap();
        let r = NodeRecord::parse(&record).unwrap();
        let right = MemberCheck::new(tls.cert_verifier.load().chain.clone(), std::slice::from_ref(&ca_cert));
        let mut wrong = right.clone();
        wrong.cas[0].1 = pair(9).secret().public().clone();
        let now = crate::sim_seam::wall_now_ms();
        let (fleet, refused) = (tls.fleet(), Err(NodeRecordError::Endorsement));

        let (verdict, genuine) = right.record_knowing(&r, fleet, None, now);
        assert_eq!(verdict, Ok(()));
        let (verdict, not) = wrong.record_knowing(&r, fleet, None, now);
        assert_eq!(verdict, refused);
        assert_eq!(right.record_knowing(&r, fleet, not, now), (Ok(()), genuine), "a refusal under another key: tried again");
        assert_eq!(wrong.record_knowing(&r, fleet, genuine, now), (refused, not), "an acceptance under another key: tried again");
        let other_fleet = FleetId::from_bytes([9; 32]).unwrap();
        assert_eq!(right.record_knowing(&r, other_fleet, genuine, now).0, refused, "another fleet");

        // Under the same keys it is used, and nothing is checked: the opposite of the truth is believed.
        let turned = genuine.map(|k| super::super::EndorsementVerdict { genuine: false, ..k });
        assert_eq!(right.record_knowing(&r, fleet, turned, now), (refused, turned));
        let turned = not.map(|k| super::super::EndorsementVerdict { genuine: true, ..k });
        assert_eq!(wrong.record_knowing(&r, fleet, turned, now), (Ok(()), turned));

        let other = imp::generate_ca_at_generation_for_test(fleet, 0);
        let strangers = MemberCheck::new(node("known-other").0.cert_verifier.load().chain.clone(), &[other.0.as_ref().to_vec()]);
        assert_eq!(strangers.record_knowing(&r, fleet, genuine, now), (Err(NodeRecordError::Chain), None), "the chain is judged whatever is known");
    }

    /// **A verdict on the dates holds on the side of them where it was reached**, and the edges are the chain check's own: the
    /// second a certificate begins and the second it ends are inside.
    #[test]
    fn a_verdict_holds_on_its_side_of_the_dates() {
        use super::super::CertSpan;
        let (tls, ..) = node("span");
        let cert = tls.node_cert_der();
        let (Some((Some(from), Some(to))), member) = (super::super::cert_validity_ms(&cert), tls.cert_verifier.load_full()) else { panic!("its dates") };
        let moments = [0, from - 1, from, from + 1, to - 1, to, to + 999, to + 1_000, u64::MAX / 2];
        let valid = moments.map(|at| member.chains(&cert, at));
        assert_eq!(valid, [false, false, true, true, true, true, true, false, false]);
        for (i, judged) in moments.iter().enumerate() {
            let span = CertSpan::of(&cert, *judged);
            for (k, now) in moments.iter().enumerate() {
                let same = (i < 2) == (k < 2) && (i > 6) == (k > 6);
                assert_eq!(span.holds(*now), same, "judged at {judged}, asked at {now}");
                assert!(!span.holds(*now) || valid[i] == valid[k], "a verdict that holds is the one the check gives now");
            }
        }
    }

    /// A certificate file reads back as the record, to a TLS library as the one certificate, and says what is missing.
    #[test]
    fn a_certificate_file_holds_the_record() {
        let (tls, ..) = node("file");
        let record = tls.node_record();
        let text = to_pem(&record).unwrap();
        assert_eq!(from_pem(&text).unwrap(), record);
        assert_eq!(imp::pem_certs(text.as_bytes()).unwrap().len(), 1, "one certificate to anything that reads PEM");
        assert_eq!(imp::pem_cert_to_der(&text).unwrap().as_ref(), tls.node_cert_der());
        let alone = &text[..text.find("-----BEGIN MYCELIUM").unwrap()];
        assert_eq!(NodeRecord::parse(&from_pem(alone).unwrap()).unwrap_err(), NodeRecordError::NoEndorsement);
        assert!(from_pem(&format!("{text}{}", &text[alone.len()..])).unwrap_err().contains("more than one"));
        assert!(from_pem("").is_err());
    }
}
