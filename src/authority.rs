//! **`mycelium authority`**: the key of an authority over a fleet, and the two things it signs, a member's removal and a policy
//! over who may provide a capability ([`mycelium_core::tls::standing`]).
//!
//! **Everything here works on files and never on the network.** The key is made and kept where no node runs. What it signs is
//! written to a file that a person can read; `mycelium authority carry` hands that to a node, from any host.
//!
//! An authority's directory holds its key, the fleet it is for (it refuses another), and a list of all it has signed. From the
//! list a new key can sign the same again ([`sign_again`](crate::authority::sign_again)), which is how a key is replaced.

use mycelium_core::sig::{FleetId, KeyId};
use mycelium_core::tls::key_file::PairKey;
use mycelium_core::tls::standing::{StandingRecord, Statement};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const KEY: &str = "authority.key.pem";
const ABOUT: &str = "authority.json";
const SIGNED: &str = "signed.jsonl";

/// An authority's directory, opened.
#[derive(Debug)]
pub struct Authority {
    dir: PathBuf,
    key: PairKey,
    pub fleet: FleetId,
}

/// Write `bytes` to a file that is not there yet, and to disk. `private`: for its owner's eyes only.
fn create(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    open.open(path).and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all())).map_err(|e| format!("{}: {e}", path.display()))
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn now_ms() -> u64 {
    mycelium_core::sim_seam::wall_now_ms()
}

impl Authority {
    /// Make a key in `dir`, for the fleet of the CA whose certificate is at `ca_cert`. Never over a file.
    pub fn make(dir: &Path, ca_cert: &Path) -> Result<Self, String> {
        let pem = read(ca_cert)?;
        let der = crate::tls_renew::first_certificate(&pem).ok_or_else(|| format!("{}: it holds no certificate", ca_cert.display()))?;
        let fleet = mycelium_core::tls::fleet_profile(&der).map_err(|e| format!("{}: {e}", ca_cert.display()))?.fleet;
        for name in [KEY, ABOUT, SIGNED] {
            if dir.join(name).exists() {
                return Err(format!("{} exists: an authority has a directory of its own, give --out another", dir.join(name).display()));
            }
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let made = Self { dir: dir.to_path_buf(), key: PairKey::generate()?, fleet };
        create(&dir.join(KEY), made.key.to_pem()?.as_bytes(), true)?;
        create(&dir.join(ABOUT), format!("{:#}\n", json!({ "fleet_id": fleet.to_string(), "authority": made.line() })).as_bytes(), false)?;
        create(&dir.join(SIGNED), b"", false)?;
        Ok(made)
    }

    pub fn open(dir: &Path) -> Result<Self, String> {
        let about: Value = serde_json::from_str(&read(&dir.join(ABOUT))?).map_err(|e| format!("{}: {e}", dir.join(ABOUT).display()))?;
        let key = PairKey::read(&dir.join(KEY)).map_err(|e| format!("{}: {e}", dir.join(KEY).display()))?;
        let fleet = about["fleet_id"].as_str().and_then(KeyId::from_hex).and_then(|id| FleetId::from_bytes(*id.as_bytes()))
            .ok_or_else(|| format!("{}: it names no fleet", dir.join(ABOUT).display()))?;
        let opened = Self { dir: dir.to_path_buf(), key, fleet };
        if about["authority"].as_str() != Some(opened.line().as_str()) {
            return Err(format!("{}: it is of another key than {KEY} beside it", dir.join(ABOUT).display()));
        }
        Ok(opened)
    }

    /// The entry for a node's `membership_authorities` or `capability_authorities`.
    pub fn line(&self) -> String {
        format!("pair:{}", self.key.secret().public().id())
    }

    /// What this authority signed, in the order it did.
    pub fn signed(&self) -> Result<Vec<StandingRecord>, String> {
        listed(&self.dir)
    }

    /// Sign `statement` and write the file `out`, never over one. It is on the authority's list first. A policy is dated after
    /// every earlier one of this authority for the capability, whatever the clock says, so that it is the one that stands.
    pub fn sign(&self, mut statement: Statement, out: &Path) -> Result<StandingRecord, String> {
        if out.exists() {
            return Err(format!("{} exists: give --out another name", out.display()));
        }
        let place = statement.place();
        let last = self.signed()?.iter().filter(|r| r.statement.place() == place).map(|r| r.statement.issued_at_ms()).max();
        let at = match &mut statement {
            Statement::Removal(r) => &mut r.issued_at_ms,
            Statement::Policy(p) => &mut p.issued_at_ms,
        };
        // And after its own date, when it is one of an earlier key signed again.
        *at = now_ms().max(last.map_or(0, |ms| ms + 1)).max(*at + 1);
        let record = StandingRecord::sign(&self.key, self.fleet, statement)?;
        let mut line = json!({ "place": place, "issued_at_ms": record.statement.issued_at_ms(), "record": encode(&record) }).to_string();
        line.push('\n');
        let list = self.dir.join(SIGNED);
        std::fs::OpenOptions::new().append(true).open(&list).and_then(|mut f| f.write_all(line.as_bytes()).and_then(|()| f.sync_all()))
            .map_err(|e| format!("{}: {e}", list.display()))?;
        create(out, record.to_text().as_bytes(), false).map_err(|e| format!("{e}. It is on the authority's list, and is in force nowhere: run the command again"))?;
        Ok(record)
    }
}

fn encode(record: &StandingRecord) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(record.encode())
}

fn listed(dir: &Path) -> Result<Vec<StandingRecord>, String> {
    use base64::Engine as _;
    let list = dir.join(SIGNED);
    let bad = |n: usize| format!("{}: line {} is not a record this command wrote", list.display(), n + 1);
    read(&list)?.lines().enumerate().map(|(n, line)| {
        let v: Value = serde_json::from_str(line).map_err(|_| bad(n))?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(v["record"].as_str().unwrap_or_default()).map_err(|_| bad(n))?;
        StandingRecord::decode(&bytes).map_err(|_| bad(n))
    }).collect()
}

/// **Sign with `new` what the authority in `old` said that still stands**: every removal, and the last policy of each capability.
/// One file for each in `out`. The old key is not needed, only its list. Each is dated after the one it repeats, whatever the clock
/// says, so that it stands over it.
pub fn sign_again(new: &Authority, old: &Path, out: &Path) -> Result<Vec<(PathBuf, StandingRecord)>, String> {
    let mut last: BTreeMap<String, Statement> = BTreeMap::new();
    // Its own records alone: whoever can write to the list must not have the new key sign theirs.
    let about: Value = serde_json::from_str(&read(&old.join(ABOUT))?).map_err(|e| format!("{}: {e}", old.join(ABOUT).display()))?;
    let by = mycelium_core::tls::standing::parse_authority(about["authority"].as_str().unwrap_or_default()).map_err(|e| format!("{}: {e}", old.join(ABOUT).display()))?;
    for r in listed(old)? {
        r.check(new.fleet, &[by]).map_err(|e| format!("{}: {}: {e}", old.display(), r.statement.place()))?;
        last.insert(r.statement.place(), r.statement);
    }
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    last.into_iter().enumerate().map(|(n, (_, statement))| {
        let kind = if matches!(statement, Statement::Removal(_)) { "removal" } else { "policy" };
        let file = out.join(format!("{:03}-{kind}.txt", n + 1));
        new.sign(statement, &file).map(|r| (file, r))
    }).collect()
}

/// A record as JSON: what `mycelium authority --format json` prints and `POST /gateway/authority/carry` answers.
pub fn record_json(record: &StandingRecord) -> Value {
    let by = record.signer().map(|k| format!("pair:{k}")).unwrap_or_default();
    match &record.statement {
        Statement::Removal(r) => json!({
            "says": "member_removed", "node": r.node.to_string(), "keys": r.keys.iter().map(|k| k.iter().map(|b| format!("{b:02x}")).collect::<String>()).collect::<Vec<_>>(),
            "reason": r.reason, "issued_at_ms": r.issued_at_ms, "authority": by, "can_be_undone": false,
        }),
        Statement::Policy(p) => json!({
            "says": "capability_policy", "capability": format!("{}/{}", p.namespace, p.name), "required_roles": p.required_roles,
            "reason": p.reason, "issued_at_ms": p.issued_at_ms, "authority": by, "can_be_undone": true,
        }),
    }
}

/// The document `--format json` prints.
pub fn document(command: &str, fields: Value) -> Value {
    let mut doc = json!({ "schema": "mycelium.authority/1", "command": command });
    if let (Some(doc), Value::Object(fields)) = (doc.as_object_mut(), fields) {
        doc.extend(fields);
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycelium_core::tls::standing::{CapabilityPolicy, MemberRemoval};

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("myc-authority-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn policy(roles: &[&str]) -> Statement {
        Statement::Policy(CapabilityPolicy { namespace: "grid".into(), name: "forecast".into(), required_roles: roles.iter().map(|r| r.to_string()).collect(), issued_at_ms: 0, reason: "r".into() })
    }
    fn removal(node: &str) -> Statement {
        Statement::Removal(MemberRemoval { node: node.parse().unwrap(), keys: vec![], issued_at_ms: 0, reason: "r".into() })
    }
    fn key_of(a: &Authority) -> [KeyId; 1] {
        [mycelium_core::tls::standing::parse_authority(&a.line()).unwrap()]
    }

    /// Put a policy on `a`'s list that it signed while its clock ran an hour ahead: when that was.
    fn signed_ahead(a: &Authority, roles: &[&str]) -> u64 {
        let ahead = now_ms() + 3_600_000;
        let Statement::Policy(mut p) = policy(roles) else { unreachable!() };
        p.issued_at_ms = ahead;
        let r = StandingRecord::sign(&a.key, a.fleet, Statement::Policy(p)).unwrap();
        let line = json!({ "place": r.statement.place(), "issued_at_ms": ahead, "record": encode(&r) }).to_string() + "\n";
        std::fs::OpenOptions::new().append(true).open(a.dir.join(SIGNED)).unwrap().write_all(line.as_bytes()).unwrap();
        ahead
    }

    /// A key is made once in a directory, for one fleet; what is signed reads back from its file and from the list; no file is
    /// written over; a policy is dated after the authority's last one even where the clock went back.
    #[test]
    fn an_authority_signs_for_its_fleet_and_keeps_a_list() {
        let base = dir("signs");
        crate::mint_ca(&base.join("ca")).unwrap();
        let a = Authority::make(&base.join("ops"), &base.join("ca/ca-cert.pem")).unwrap();
        assert!(Authority::make(&base.join("ops"), &base.join("ca/ca-cert.pem")).unwrap_err().contains("exists"));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(base.join("ops").join(KEY)).unwrap().permissions()) & 0o777, 0o600);
        let a = { drop(a); Authority::open(&base.join("ops")).unwrap() };
        let out = base.join("one.txt");
        let first = a.sign(policy(&["operator"]), &out).unwrap();
        assert_eq!(StandingRecord::from_text(&std::fs::read_to_string(&out).unwrap()), Ok(first.clone()));
        assert_eq!(first.check(a.fleet, &key_of(&a)), Ok(()));
        assert!(a.sign(policy(&[]), &out).unwrap_err().contains("exists"));
        let second = a.sign(policy(&[]), &base.join("two.txt")).unwrap();
        assert!(second.statement.issued_at_ms() > first.statement.issued_at_ms());
        assert_eq!(a.signed().unwrap(), [first, second], "the refused one is not on the list");
        let ahead = signed_ahead(&a, &["operator"]);
        assert!(a.sign(policy(&[]), &base.join("three.txt")).unwrap().statement.issued_at_ms() > ahead, "UNDER its own earlier one, now that the clock is right again");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// **A key is replaced from the list alone**: the new one signs every removal and the last policy of each capability, for the
    /// same fleet and no other.
    #[test]
    fn a_new_key_signs_again_what_stands() {
        let base = dir("again");
        for ca in ["ca", "other"] {
            crate::mint_ca(&base.join(ca)).unwrap();
        }
        let old = Authority::make(&base.join("old"), &base.join("ca/ca-cert.pem")).unwrap();
        for (n, s) in [removal("10.0.0.8:7000"), policy(&["a"]), removal("10.0.0.9:7000"), policy(&["b"])].into_iter().enumerate() {
            old.sign(s, &base.join(format!("{n}.txt"))).unwrap();
        }
        let ahead = signed_ahead(&old, &["b"]);
        std::fs::remove_file(base.join("old").join(KEY)).unwrap();
        let new = Authority::make(&base.join("new"), &base.join("ca/ca-cert.pem")).unwrap();
        let made = sign_again(&new, &base.join("old"), &base.join("out")).unwrap();
        let says: Vec<String> = made.iter().map(|(_, r)| r.to_text().lines().next().unwrap().to_string()).collect();
        assert_eq!(says, ["capability grid/forecast: only members with one of these roles may provide it: b", "10.0.0.8:7000 is removed from the fleet", "10.0.0.9:7000 is removed from the fleet"]);
        assert!(made.iter().all(|(file, r)| file.exists() && r.check(new.fleet, &key_of(&new)).is_ok()));
        assert!(made[0].1.statement.issued_at_ms() > ahead, "UNDER the old key's, which was dated ahead");
        // A record of somebody else's on the list.
        let thief = Authority::make(&base.join("thief"), &base.join("ca/ca-cert.pem")).unwrap();
        thief.sign(removal("10.0.0.7:7000"), &base.join("thief.txt")).unwrap();
        let list = base.join("old").join(SIGNED);
        let (whole, theirs) = (std::fs::read(&list).unwrap(), std::fs::read(base.join("thief").join(SIGNED)).unwrap());
        std::fs::write(&list, [&whole[..], &theirs[..]].concat()).unwrap();
        assert!(sign_again(&new, &base.join("old"), &base.join("out3")).unwrap_err().contains("does not list"), "SIGNED: another key's removal");
        std::fs::write(&list, whole).unwrap();
        let elsewhere = Authority::make(&base.join("elsewhere"), &base.join("other/ca-cert.pem")).unwrap();
        assert!(sign_again(&elsewhere, &base.join("old"), &base.join("out2")).unwrap_err().contains("made for fleet"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
