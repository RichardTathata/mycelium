//! **`mycelium tls renew`**: certificates made again before they end, at the CA's directory and from the certificates alone.
//!
//! The CA's host sees no fleet, so it cannot know which keys were revoked or which members removed. The operator brings that as a
//! file, [`Ended`](crate::tls_renew::Ended), read from a gateway (`mycelium identity revocations --records --format json`), or says that there is none.
//! Each revocation in it proves itself and is checked here; the gateway is trusted for the list being whole. **A mistake is
//! soft**: the fleet counts a revocation of a key whatever certificate the key has, so a renewed one brings nothing back.

use crate::{NodeId, SignedCaRevocation, SignedRevocation};
use mycelium_core::tls::{self, FleetProfile, NodeRecord, Renewed};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What the fleet ended: keys revoked, and members removed.
#[derive(Debug, Default)]
pub struct Ended {
    keys: HashSet<(NodeId, [u8; 32])>,
    members: HashSet<NodeId>,
    /// Records in the file that do not prove what they say. They count for nothing.
    pub unproven: usize,
    /// When the gateway made the list, ms on its clock.
    pub listed_at_ms: u64,
}

impl Ended {
    /// Read the file at `path`, for the fleet of the CA in `ca_dir`.
    pub fn read(path: &Path, ca_dir: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let pem = ca_dir.join("ca-cert.pem");
        let ca = tls::fleet_profile(&first_certificate(&std::fs::read_to_string(&pem).map_err(|e| format!("{}: {e}", pem.display()))?)
            .ok_or_else(|| format!("{}: no certificate", pem.display()))?).map_err(|e| format!("{}: {e}", pem.display()))?;
        Self::from_json(&text, &ca).map_err(|why| format!("{}: {why}", path.display()))
    }

    /// The list `GET /gateway/identity/revoked?records=true` gives, checked against `ca`.
    pub fn from_json(text: &str, ca: &FleetProfile) -> Result<Self, String> {
        use base64::Engine as _;
        let hint = "write it with `mycelium identity revocations --records --format json`";
        let doc: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("it is not JSON ({e}): {hint}"))?;
        let list = doc["revocations"].as_array().ok_or_else(|| format!("it lists no revocations: {hint}"))?;
        let members = doc["removed_members"].as_array().ok_or_else(|| format!("it lists no removed members: {hint}"))?;
        if doc["fleet_id"].as_str() != Some(ca.fleet.to_string().as_str()) {
            return Err(format!("it is the list of fleet {}, and this CA is of fleet {}", doc["fleet_id"].as_str().unwrap_or("(not said)"), ca.fleet));
        }
        if let Some(node) = doc["node"].as_str() {
            return Err(format!("it is the list of {node} alone, and says nothing of the other nodes' keys: {hint}, without --node"));
        }
        let listed_at_ms = doc["listed_at_ms"].as_u64().filter(|ms| *ms > 0).ok_or_else(|| format!("it does not say when it was made: {hint}"))?;
        let mut out = Self { listed_at_ms, ..Self::default() };
        for m in members {
            let name = m.as_str().unwrap_or_default();
            out.members.insert(name.parse().map_err(|_| format!("`{m}` is no member"))?);
        }
        for r in list {
            let record = r["record"].as_str().ok_or_else(|| format!("a revocation in it has no `record`, so it proves nothing: {hint}"))?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(record).map_err(|_| "a `record` in it is not base64".to_string())?;
            match proven(&bytes, ca) {
                Some(key) => drop(out.keys.insert(key)),
                None => out.unproven += 1,
            }
        }
        Ok(out)
    }

    /// How old the list is by the clock of this host, for the person who renews.
    pub fn age(&self, now_ms: u64) -> String {
        let made = tls::utc(self.listed_at_ms);
        let Some(old) = now_ms.checked_sub(self.listed_at_ms) else {
            return format!("the list of what the fleet revoked is dated {made}, AHEAD OF THIS HOST'S CLOCK ({}): one of the two clocks is wrong", tls::utc(now_ms));
        };
        let age = match old / 60_000 { m @ 0..=119 => format!("{m} minutes"), m @ 120..=2_879 => format!("{} hours", m / 60), m => format!("{} DAYS", m / 1_440) };
        format!("the list of what the fleet revoked was made {made}, {age} ago; what it revoked since is not on it")
    }

    /// Why `node`'s `key` is not to be certified again, and what to do instead.
    pub fn why(&self, node: &NodeId, key: &[u8; 32]) -> Option<String> {
        if self.members.contains(node) {
            return Some(format!(
                "{node} was removed from the fleet, and a removal is of the name, for good. The machine comes back only under another node \
                 id: `mycelium tls issue --ca-dir <dir> --node <new ip:port> --out <dir>`"
            ));
        }
        self.keys.contains(&(node.clone(), *key)).then(|| format!("its key was revoked, so nobody would believe it. Issue a new key: `mycelium tls issue --ca-dir <dir> --node {node} --out <dir> --force`"))
    }
}

/// The node and the key that the revocation in `bytes` ends, when `ca` stands behind it: signed by the CA itself, or by a key of
/// the same node that the CA certified first after the one it ends.
fn proven(bytes: &[u8], ca: &FleetProfile) -> Option<(NodeId, [u8; 32])> {
    if let Ok(r) = SignedCaRevocation::decode(bytes) {
        return r.verify(ca.fleet, std::slice::from_ref(&ca.key)).then(|| (r.revocation.node_id.clone(), r.revocation.revoked_key));
    }
    let r = SignedRevocation::decode(bytes).ok()?;
    let first = |record: &[u8]| NodeRecord::parse(record).ok().filter(|c| c.check_endorsement(ca).is_ok()).map(|c| c.first_issued_ms);
    let ranks = first(&r.revoker_record)? > first(&r.revoked_record)?;
    (ranks && r.verify_signature(ca.fleet)).then(|| (r.revocation.node_id.clone(), r.revocation.revoked_key))
}

pub(crate) fn first_certificate(pem: &str) -> Option<Vec<u8>> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    CertificateDer::from_pem_slice(pem.as_bytes()).ok().map(|c| c.to_vec())
}

/// When the certificate in `pem` ends, ms since 1970.
pub fn ends_ms(pem: &str) -> Option<u64> {
    tls::cert_not_after_ms(&first_certificate(pem)?)
}

/// What to doubt of a certificate that ends at `ends_ms` and was just made by the CA in `ca_dir`, for the operator who is there to look at a clock.
///
/// A clock that is behind makes certificates that end early, and nothing else shows it: each is valid, and by the same clock far from its end. What
/// can show it is the CA's own list, where a key first certified later than now was certified by a clock that was right, or by one ahead.
pub fn doubts(ca_dir: &Path, ends_ms: u64) -> Vec<String> {
    let now = mycelium_core::sim_seam::wall_now_ms();
    let newest = tls::issue_list::read(ca_dir).unwrap_or_default().into_iter().map(|i| i.first_issued_ms).max().unwrap_or(0);
    let mut out = Vec::new();
    if newest > now.saturating_add(300_000) {
        out.push(format!(
            "this host's clock says {}, and the CA certified a key on {}: one of the two clocks was wrong. If it is this one, this certificate ends \
             too early: set the clock right and make it again",
            tls::utc(now), tls::utc(newest)
        ));
    }
    if ends_ms <= now.saturating_add(tls::CERT_RENEW_BEFORE_MS) {
        out.push(format!("this certificate ends {}, in {} days, because its CA does", tls::utc(ends_ms), ends_ms.saturating_sub(now) / 86_400_000));
    }
    out
}

/// What became of one file.
#[derive(Debug)]
pub enum Outcome {
    Renewed { to: PathBuf, made: Renewed },
    /// The one there already ends as late as a new one would.
    Kept { name: String, ends_ms: u64 },
    Refused(String),
}

/// The certificates at `path`: the file, or a directory's `.pem` files that hold a certificate, not its CA's, a commitment or a key.
pub fn certificates(path: &Path) -> std::io::Result<Vec<PathBuf>> {
    if !path.is_dir() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut out = Vec::new();
    for entry in std::fs::read_dir(path)? {
        let file = entry?.path();
        if file.extension().is_some_and(|e| e == "pem") && file.is_file() {
            let text = String::from_utf8_lossy(&std::fs::read(&file)?).into_owned();
            let ca = first_certificate(&text).is_some_and(|der| tls::is_ca_certificate(&der) != Some(false));
            if text.contains("-----BEGIN CERTIFICATE-----") && !text.contains("PRIVATE KEY-----") && !ca {
                out.push(file);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Certify the key of the certificate in `file` again, and write the new one under the same name in `out_dir`, never over a file.
pub fn renew(ca_dir: &Path, file: &Path, out_dir: &Path, ended: &Ended) -> Outcome {
    let run = || -> Result<Outcome, String> {
        let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
        let to = out_dir.join(file.file_name().ok_or("it has no file name")?);
        if to.exists() {
            return Err(format!("{} exists: give --out another directory", to.display()));
        }
        let made = tls::renew_certificate(ca_dir, &text, &|node, key| ended.why(node, key)).map_err(|e| e.to_string())?;
        if made.ends_ms <= made.ended_ms {
            return Ok(Outcome::Kept { name: made.name, ends_ms: made.ended_ms });
        }
        std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&to).map_err(|e| format!("{}: {e}", to.display()))?;
        std::io::Write::write_all(&mut f, made.pem.as_bytes()).and_then(|()| f.sync_all()).map_err(|e| format!("{}: {e}", to.display()))?;
        Ok(Outcome::Renewed { to, made })
    };
    run().unwrap_or_else(Outcome::Refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    /// **A clock a year behind is said where the certificate is made**, since the certificate itself shows nothing: it is valid, and ends a year after that
    /// clock's now, which is today. And one that ends soon because its CA does.
    #[test]
    fn a_certificate_made_by_a_wrong_clock_or_a_ca_near_its_end_is_doubted() {
        use mycelium_core::sim_seam::{step_wall_clock_for_test as step, wall_now_ms};
        const DAY: i64 = 86_400_000;
        let dir = std::env::temp_dir().join(format!("myc-doubts-{}-{}", std::process::id(), crate::test_util::alloc_port()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::mint_ca(&dir).unwrap();
        let made = |port: u16| {
            let (cert, _) = crate::issue_node_cert(&dir, &NodeId::new("127.0.0.1", port).unwrap(), &dir.join("out")).unwrap();
            let ends = ends_ms(&std::fs::read_to_string(cert).unwrap()).unwrap();
            (ends, doubts(&dir, ends))
        };
        let now = wall_now_ms();
        let (_, good) = made(9001);
        step(-365 * DAY);
        let (early, behind) = made(9002);
        step(tls::CA_LIFETIME_MS as i64 - 20 * DAY);
        let (_, last) = made(9003);
        step(0);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(good.is_empty(), "{good:?}");
        assert!(early < now + DAY as u64, "the plant: it ends today");
        assert!(behind.len() == 1 && behind[0].contains("one of the two clocks was wrong"), "{behind:?}");
        assert!(last.len() == 1 && last[0].contains("because its CA does"), "{last:?}");
    }

    /// **A list is of the whole fleet, of this one, and says when it was made**; a member it calls removed and a key it proves revoked are not
    /// certified again, and a record that another CA made ends nothing and is counted. A list of one node taken for the whole fleet's
    /// would renew another node's revoked key without a word.
    #[test]
    fn a_list_of_what_ended_is_whole_dated_and_proven() {
        let dir = std::env::temp_dir().join(format!("myc-renew-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (ca, other) = (dir.join("ca"), dir.join("other"));
        for d in [&ca, &other] {
            crate::mint_ca(d).unwrap();
        }
        let profile = tls::fleet_profile(&first_certificate(&std::fs::read_to_string(ca.join("ca-cert.pem")).unwrap()).unwrap()).unwrap();
        let node = |n: u8| format!("10.0.0.{n}:7000").parse::<NodeId>().unwrap();
        let word = |ca: &Path, n: u8| {
            let (cert, _) = crate::issue_node_cert(ca, &node(n), &dir.join(format!("made-{n}"))).unwrap();
            let pem = std::fs::read_to_string(&cert).unwrap();
            let r = crate::revoke_node_key(ca, &node(n), crate::RevokedKey::Certificate(&pem), crate::RevocationKind::Stolen, 1, None).unwrap();
            serde_json::json!({ "record": base64::engine::general_purpose::STANDARD.encode(r.encode()) })
        };
        let whole = serde_json::json!({
            "fleet_id": profile.fleet.to_string(), "node": null, "listed_at_ms": 5_000, "revocations": [word(&ca, 1), word(&other, 2)], "removed_members": ["10.0.0.3:7000"],
        });
        let read = |change: &dyn Fn(&mut serde_json::Value)| { let mut d = whole.clone(); change(&mut d); Ended::from_json(&d.to_string(), &profile) };
        let of_one = read(&|d| d["node"] = "10.0.0.1:7000".into()).unwrap_err();
        let undated = read(&|d| { d.as_object_mut().unwrap().remove("listed_at_ms"); }).unwrap_err();
        let no_time = read(&|d| d["listed_at_ms"] = 0.into()).unwrap_err();
        let ended = read(&|_| {}).unwrap();
        let ages = [4_999, 5_000 + 60_000 * 7, 5_000 + 3_600_000 * 5, 5_000 + 86_400_000 * 3].map(|now| ended.age(now));
        // The third is not on the CA's list as ended: only the fleet's says so.
        let (cert, _) = crate::issue_node_cert(&ca, &node(3), &dir.join("made-3")).unwrap();
        let removed = renew(&ca, &cert, &dir.join("out"), &ended);
        let nothing = !dir.join("out").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(of_one.contains("alone") && of_one.contains("without --node"), "{of_one}");
        assert!(undated.contains("when it was made") && no_time == undated, "{undated} {no_time}");
        for (age, says) in ages.iter().zip(["AHEAD OF THIS HOST'S CLOCK", " 7 minutes ago", " 5 hours ago", " 3 DAYS ago"]) {
            assert!(age.contains(says), "{age}");
        }
        assert_eq!((ended.unproven, ended.listed_at_ms, ended.keys.len()), (1, 5_000, 1));
        assert!(ended.keys.iter().all(|(n, key)| *n == node(1) && ended.why(n, key).is_some_and(|w| w.contains("revoked"))));
        let Outcome::Refused(why) = removed else { panic!("RENEWED: a removed member: {removed:?}") };
        assert!(why.contains("another node id") && why.contains("--ca-dir <dir> --node <new ip:port> --out <dir>") && nothing, "{why}");
    }
}
