//! **`mycelium tls show`**: what the certificates and key files in a directory are, before a node or a command reads them.
//!
//! Each file is read as the node would read it, by the same functions, so a file listed as refused is one a node or
//! `mycelium tls` refuses for the same reason. Nothing is written, and no private byte is returned: a key file is shown by
//! its public half's id.
//!
//! A node's endorsement is checked when the CA's certificate is in the same directory. **Not checked:** that a certificate
//! was signed by the CA beside it, that a key file is a certificate's, revocation and removal. A node judges those.

use mycelium_core::sig::{PublicKey, Suite};
use mycelium_core::tls::{self, issue_list::{self, Issued, ISSUE_LIST_FILE}, key_file::{KeyFileError, PairKey}, FleetProfile, NodeRecord};
use rustls::pki_types::{pem::PemObject, CertificateDer};
use serde::Serialize;
use std::path::Path;

/// One file, or one of the certificates in it. A field that does not apply is absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Shown {
    /// The file's path.
    pub path: String,
    /// `ca`, `node`, `client`, `consent`, `certificate` (none of those), `commitment`, `key`, `client_key`,
    /// `issue_list` or `other`.
    pub kind: &'static str,
    /// Why Mycelium 3.0 refuses it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Whom it names: a node, a client's or a consent principal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<String>,
    /// The fleet's id: a CA's, or a commitment's successor's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fleet_id: Option<String>,
    /// `true` when the id is this CA's own claim. A first CA's id is the hash of its keys, checked here; a successor's keys
    /// are new, and only the commitment of the CA before it (`ca-commit.pem`) ties it to the fleet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fleet_id_claimed: bool,
    /// The CA's generation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    /// The key's id, as a signature's hint begins (`docs/reference/signatures.md`): the pair's for a CA, a node and a key
    /// file, the one key's for a client or consent certificate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    /// A node's Ed25519 public key, 64 hex digits, from its certificate: what a revocation names, and `mycelium identity revoke --key` takes.
    /// Never read from a key file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    /// A node's certificate: `valid` when the CA in the same directory endorsed its key, `unchecked` when that CA is not here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endorsement: Option<&'static str>,
    /// When the CA first certified this key for this name, ms since the epoch: what ranks a name's keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_issued_ms: Option<u64>,
    /// `true` when the issue list in the same directory holds a newer key for the name.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub replaced: bool,
    /// `true` when the issue list in the same directory says the CA revoked this key.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub revoked: bool,
    /// An issue list's length: how many keys the CA has certified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_keys: Option<usize>,
    /// The commonName of the CA that issued it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issued_by: Option<String>,
    /// When it ends, ms since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_after_ms: Option<u64>,
    /// Whole days until then; negative once it has ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub days_left: Option<i64>,
}

impl Shown {
    fn new(path: &Path, kind: &'static str) -> Self {
        Self { path: path.display().to_string(), kind, ..Self::default() }
    }

    /// The text form: the file and what it is, then a line for each thing known.
    pub fn render(&self) -> String {
        let what = match self.kind {
            "ca" => "a CA certificate",
            "node" => "a node's certificate",
            "client" => "a client's certificate",
            "consent" => "a consent certificate",
            "certificate" => "a certificate that names no node, client or person",
            "commitment" => "a CA's commitment to its successor",
            "key" => "a CA's or a node's private key",
            "client_key" => "a client's private key",
            "issue_list" => "the list of keys this CA has certified",
            _ => "neither a certificate nor a key this reads",
        };
        let mut out = format!("{}: {what}\n", self.path);
        let mut line = |name: &str, value: Option<String>| {
            if let Some(v) = value {
                out.push_str(&format!("  {name:<11} {v}\n"));
            }
        };
        line("REFUSED", self.refused.clone());
        line("names", self.names.clone());
        line("fleet", self.fleet_id.as_ref().map(|id| if self.fleet_id_claimed {
            format!("{id} (this CA's claim: only the CA before it can confirm it, in ca-commit.pem)")
        } else {
            id.clone()
        }));
        line("generation", self.generation.map(|g| g.to_string()));
        line("key id", self.key_id.clone());
        line("public key", self.public_key.as_ref().map(|k| format!("{k} (for `mycelium identity revoke --key`)")));
        line("certified", self.first_issued_ms.map(|ms| format!("first {}", tls::utc(ms))));
        line("endorsed", self.endorsement.map(|e| if e == "valid" { "by the CA here".into() } else { "yes; not checked, its CA is not here".into() }));
        line("replaced", self.replaced.then(|| "the issue list here holds a newer key for this name".into()));
        line("REVOKED", self.revoked.then(|| "by the CA, says the issue list here".into()));
        line("keys", self.issued_keys.map(|n| n.to_string()));
        line("issued by", self.issued_by.clone());
        line("ends", self.days_left.map(|d| if d < 0 { format!("ENDED {} days ago", -d) } else { format!("in {d} days") }));
        out
    }
}

/// What the other files in a certificate's directory say of it.
#[derive(Default)]
struct Beside {
    cas: Vec<FleetProfile>,
    list: Vec<Issued>,
}

impl Beside {
    fn at(dir: &Path) -> Self {
        let ca = std::fs::read(dir.join("ca-cert.pem")).ok().and_then(|b| CertificateDer::from_pem_slice(&b).ok());
        Self { cas: ca.and_then(|der| tls::fleet_profile(&der).ok()).into_iter().collect(), list: issue_list::read(dir).unwrap_or_default() }
    }

    fn revoked(&self, key_id: Option<&str>) -> bool {
        key_id.is_some_and(|id| self.list.iter().any(|i| i.key_id == id && i.revoked.is_some()))
    }

    fn replaced(&self, name: &str, first: Option<u64>) -> bool {
        first.is_some_and(|first| issue_list::replaced_by(&self.list, name, first).is_some())
    }
}

/// Every certificate and key file at `path`: the file, or a directory's `.pem` and `.key` files and its issue list by name,
/// not the directories in it.
pub fn show(path: &Path) -> std::io::Result<Vec<Shown>> {
    let mut files = Vec::new();
    if path.is_dir() {
        for entry in std::fs::read_dir(path)? {
            let file = entry?.path();
            if file.is_file() && (file.extension().is_some_and(|e| e == "pem" || e == "key") || file.file_name().is_some_and(|n| n == ISSUE_LIST_FILE)) {
                files.push(file);
            }
        }
        files.sort();
    } else {
        files.push(path.to_path_buf());
    }
    let now = mycelium_core::sim_seam::wall_now_ms();
    let beside = Beside::at(if path.is_dir() { path } else { path.parent().unwrap_or(Path::new(".")) });
    let mut out = Vec::new();
    for file in files {
        let bytes = std::fs::read(&file)?;
        out.extend(show_bytes(&file, &bytes, &beside, now));
    }
    Ok(out)
}

/// What is wrong with the files taken together, when nothing is wrong with each: there are none, or they are of more than
/// one fleet. A certificate names its fleet by its issuer.
pub fn problem(files: &[Shown]) -> Option<String> {
    if files.iter().all(|f| f.kind == "other" || f.kind == "issue_list") {
        return Some("no certificate and no key file here".into());
    }
    let mut fleets: Vec<&str> = files.iter()
        .filter_map(|f| f.fleet_id.as_deref().and_then(|id| id.get(..16)).or_else(|| f.issued_by.as_deref()?.strip_prefix("Mycelium fleet ")?.get(..16)))
        .collect();
    fleets.sort_unstable();
    fleets.dedup();
    (fleets.len() > 1).then(|| format!("certificates of {} fleets here, by the first digits of their ids: {}", fleets.len(), fleets.join(", ")))
}

fn show_bytes(path: &Path, bytes: &[u8], beside: &Beside, now_ms: u64) -> Vec<Shown> {
    let text = String::from_utf8_lossy(bytes);
    if path.file_name().is_some_and(|n| n == ISSUE_LIST_FILE) {
        let mut shown = Shown::new(path, "issue_list");
        match issue_list::parse(&text) {
            Ok(list) => shown.issued_keys = Some(list.len()),
            Err(why) => shown.refused = Some(why),
        }
        return vec![shown];
    }
    if text.contains(&format!("-----BEGIN {}-----", tls::CA_COMMIT_PEM_LABEL)) {
        return vec![commitment(path, &text)];
    }
    if text.contains("PRIVATE KEY-----") || !text.contains("-----BEGIN CERTIFICATE-----") {
        return vec![key(path, bytes)];
    }
    // The file's first certificate is the one an endorsement in it is of.
    let mut record = tls::node_record::from_pem(&text).ok();
    CertificateDer::pem_slice_iter(bytes)
        .map(|der| match der {
            Ok(der) => certificate(path, &der, record.take().as_deref(), beside, now_ms),
            Err(e) => Shown { refused: Some(format!("a certificate in it cannot be read: {e}")), ..Shown::new(path, "certificate") },
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key(path: &Path, bytes: &[u8]) -> Shown {
    match PairKey::parse(bytes) {
        Ok(key) => Shown { key_id: Some(key.secret().public().id().to_string()), ..Shown::new(path, "key") },
        // A client's key is one Ed25519 key in every version, and only its file's name says it is a client's.
        Err(KeyFileError::NoSeed) if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("client-")) => Shown::new(path, "client_key"),
        Err(e @ (KeyFileError::RawKey | KeyFileError::NoSeed)) => Shown { refused: Some(e.to_string()), ..Shown::new(path, "key") },
        Err(e) if String::from_utf8_lossy(bytes).contains("PRIVATE KEY-----") => Shown { refused: Some(e.to_string()), ..Shown::new(path, "key") },
        Err(_) => Shown::new(path, "other"),
    }
}

fn commitment(path: &Path, text: &str) -> Shown {
    let mut shown = Shown::new(path, "commitment");
    match tls::CaCommitment::from_pem(text).map_err(|e| e.to_string()).and_then(|c| tls::fleet_profile(&c.successor_der).map_err(|e| e.to_string())) {
        Ok(successor) => {
            (shown.fleet_id, shown.generation) = (Some(successor.fleet.to_string()), Some(successor.generation));
            shown.fleet_id_claimed = successor.generation > 0;
            shown.key_id = Some(successor.key.id().to_string());
        }
        Err(e) => shown.refused = Some(e),
    }
    shown
}

fn certificate(path: &Path, der: &[u8], record: Option<&[u8]>, beside: &Beside, now_ms: u64) -> Shown {
    let id = |suite, key: &[u8]| PublicKey::from_bytes(suite, key).ok().map(|k| k.id().to_string());
    let mut shown = Shown::new(path, "certificate");
    if tls::is_ca_certificate(der) == Some(true) {
        shown.kind = "ca";
        match tls::fleet_profile(der) {
            Ok(p) => {
                (shown.fleet_id, shown.generation) = (Some(p.fleet.to_string()), Some(p.generation));
                shown.fleet_id_claimed = p.generation > 0;
                shown.key_id = Some(p.key.id().to_string());
            }
            Err(e) => shown.refused = Some(e.to_string()),
        }
    } else if let Some(consent) = tls::consent_identity(der) {
        (shown.kind, shown.names, shown.key_id) = ("consent", Some(consent.principal()), id(Suite::P256, &consent.point));
        dated(&mut shown, consent.first_issued_ms, &consent.principal(), beside);
    } else if let Some(client) = tls::client_identity(der) {
        (shown.kind, shown.names, shown.key_id) = ("client", Some(client.principal()), id(Suite::Ed25519, &client.key));
        dated(&mut shown, client.first_issued_ms, &client.principal(), beside);
    } else if let Some(cert) = tls::cert_identity(der) {
        shown.key_id = id(Suite::Ed25519, &cert.key);
        let nodes: Vec<&str> = cert.node_uris.iter().filter_map(|u| u.strip_prefix("mycelium://")).collect();
        if !nodes.is_empty() {
            (shown.kind, shown.names, shown.public_key) = ("node", Some(nodes.join(", ")), Some(hex(&cert.key)));
            endorsed(&mut shown, NodeRecord::parse(record.unwrap_or(der)), beside);
            dated(&mut shown, cert.first_issued_ms, &format!("node:{}", nodes[0]), beside);
        }
    }
    if shown.kind != "ca" {
        shown.issued_by = tls::cert_issuer_cn(der);
    }
    shown.not_after_ms = tls::cert_not_after_ms(der);
    shown.days_left = shown.not_after_ms.map(|end| (end as i64 - now_ms as i64).div_euclid(86_400_000));
    shown
}

/// A node's certificate as a peer reads it: its endorsement, and the pair's id when there is one.
fn endorsed(shown: &mut Shown, record: Result<NodeRecord<'_>, tls::NodeRecordError>, beside: &Beside) {
    match record {
        Err(why) => shown.refused = Some(why.to_string()),
        Ok(r) => {
            shown.key_id = r.pair().map(|k| k.id().to_string());
            shown.endorsement = Some("unchecked");
            let of = tls::cert_issuer_cn(r.cert);
            if let Some(ca) = beside.cas.iter().find(|ca| Some(tls::fleet_ca_subject(&ca.fleet, ca.generation)) == of) {
                match r.check_endorsement(ca) {
                    Ok(()) => shown.endorsement = Some("valid"),
                    Err(why) => (shown.endorsement, shown.refused) = (None, Some(why.to_string())),
                }
            }
        }
    }
}

/// When a certificate's key was first certified, and whether the issue list beside it holds a newer key for its name.
fn dated(shown: &mut Shown, first: Option<u64>, name: &str, beside: &Beside) {
    (shown.first_issued_ms, shown.replaced) = (first, beside.replaced(name, first));
    shown.revoked = beside.revoked(shown.key_id.as_deref());
    if first.is_none() && shown.refused.is_none() {
        shown.refused = Some(tls::NodeRecordError::NoFirstIssue.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CERTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/mycelium-core/tests/fixtures/certs");

    fn at(sub: &str) -> Vec<Shown> {
        show(&Path::new(CERTS).join(sub)).unwrap()
    }

    #[test]
    fn a_3_0_directory_shows_one_fleet_and_no_refusal() {
        let (first, next) = (at("fleet"), at("successor"));
        assert_eq!(first.iter().map(|s| s.kind).collect::<Vec<_>>(), ["ca", "key"]);
        assert!(first.iter().chain(&next).all(|s| s.refused.is_none()), "{first:?} {next:?}");
        assert_eq!(first[0].fleet_id, next[0].fleet_id, "a successor keeps its fleet's id");
        assert_eq!((first[0].generation, next[0].generation), (Some(0), Some(1)));
        assert_eq!((first[0].fleet_id_claimed, next[0].fleet_id_claimed), (false, true), "a successor's id is its claim");
        assert!(!first[0].render().contains("claim") && next[0].render().contains("this CA's claim"), "{}", next[0].render());
        assert_eq!(problem(&[first.clone(), next.clone()].concat()), None, "one fleet, and two CAs of it");
        assert_eq!(first[0].key_id, first[1].key_id, "the key file is the certificate's");
        assert!(first[0].days_left.unwrap() > 20_000);
        let text = first[0].render();
        assert!(text.contains("a CA certificate") && text.contains(first[0].fleet_id.as_deref().unwrap()), "{text}");
    }

    /// What an operator sees of a 2.x directory: each CA certificate and key file, refused, and why.
    #[test]
    fn every_2x_ca_and_key_is_listed_as_refused() {
        for name in ["node-own", "fleet", "successor", "operator-rsa"] {
            let shown = at(&format!("2x/{name}"));
            assert_eq!(shown.iter().map(|s| s.kind).collect::<Vec<_>>(), ["ca", "key"], "{name}");
            for s in shown {
                assert!(s.refused.as_deref().is_some_and(|r| r.contains("Mycelium 3.0")) && s.render().contains("REFUSED"), "{name}: {s:?}");
            }
        }
    }

    #[test]
    fn issued_certificates_and_keys_show_whom_they_name_and_no_private_byte() {
        let dir = std::env::temp_dir().join(format!("myc-tls-show-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ca, out) = (dir.join("ca"), dir.join("out"));
        crate::mint_ca(&ca).unwrap();
        crate::issue_node_cert(&ca, &crate::NodeId::new("10.0.0.7", 7946).unwrap(), &out).unwrap();
        crate::issue_client_cert(&ca, "fleet", "svc", &out).unwrap();
        crate::commit_successor(&ca, &dir.join("next")).unwrap();
        std::fs::write(out.join("raw.key"), [7u8; 32]).unwrap();
        let (issued, committed) = (show(&out).unwrap(), show(&ca.join("ca-commit.pem")).unwrap());
        // Beside its CA the endorsement is checked, and the issue list says which key was replaced.
        let cert = out.join("10_0_0_7_7946.cert.pem");
        let text = std::fs::read_to_string(&cert).unwrap();
        std::fs::copy(&cert, ca.join("a.pem")).unwrap();
        std::fs::write(ca.join("b.pem"), &text[..text.find("-----BEGIN MYCELIUM").unwrap()]).unwrap();
        crate::issue_node_cert(&ca, &crate::NodeId::new("10.0.0.7", 7946).unwrap(), &dir.join("again")).unwrap();
        std::fs::copy(dir.join("again/10_0_0_7_7946.cert.pem"), ca.join("c.pem")).unwrap();
        crate::mint_ca(&dir.join("other")).unwrap();
        std::fs::copy(&cert, dir.join("other/d.pem")).unwrap();
        let (beside, elsewhere) = (show(&ca).unwrap(), show(&dir.join("other/d.pem")).unwrap());
        let text: String = issued.iter().map(Shown::render).collect();
        let secrets: Vec<String> = ["10_0_0_7_7946.key.pem", "client-fleet-svc.key.pem"].iter()
            .flat_map(|f| std::fs::read_to_string(out.join(f)).unwrap().lines().filter(|l| !l.starts_with("-----")).map(str::to_string).collect::<Vec<_>>())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        let of = |kind: &str| issued.iter().filter(|s| s.kind == kind).collect::<Vec<_>>();
        assert_eq!(of("node")[0].names.as_deref(), Some("10.0.0.7:7946"));
        assert_eq!((of("node")[0].endorsement, &of("node")[0].key_id), (Some("unchecked"), &of("key")[0].key_id), "the pair the key file holds");
        let public = of("node")[0].public_key.clone().unwrap();
        assert!(public.len() == 64 && Some(&public) != of("node")[0].key_id.as_ref() && of("key").iter().all(|k| k.public_key.is_none()), "{public}");
        assert!(text.contains(&format!("public key  {public} (for `mycelium identity revoke --key`)")), "{text}");
        let by = |file: &str| beside.iter().find(|s| s.path.ends_with(file)).unwrap();
        assert_eq!((by("a.pem").endorsement, by("a.pem").replaced, &by("a.pem").refused), (Some("valid"), true, &None));
        assert_eq!((by("c.pem").endorsement, by("c.pem").replaced), (Some("valid"), false));
        assert!(by("a.pem").first_issued_ms < by("c.pem").first_issued_ms);
        assert!(by("b.pem").refused.as_deref().is_some_and(|r| r.contains("MYCELIUM KEY ENDORSEMENT")), "{:?}", by("b.pem"));
        assert_eq!((by("issued.jsonl").kind, by("issued.jsonl").issued_keys), ("issue_list", Some(3)));
        assert_eq!(elsewhere[0].endorsement, Some("unchecked"), "another fleet's CA beside it says nothing of it");
        assert!(of("node")[0].issued_by.as_deref().unwrap().starts_with("Mycelium fleet "));
        assert_eq!(of("client")[0].names.as_deref(), Some("token:fleet/svc"));
        assert_eq!(of("client_key").len(), 1);
        assert_eq!(of("key").iter().map(|s| s.refused.is_some()).collect::<Vec<_>>(), [false, true], "the raw 2.x key alone");
        assert_eq!((committed[0].kind, committed[0].generation), ("commitment", Some(1)));
        assert!(secrets.iter().all(|s| !text.contains(s.as_str())), "{text}");
    }
}
