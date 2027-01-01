//! The artifact tool — `mycelium-artifact publish | list | verify`
//! (`docs/plans/design-time-tooling.md` §10, D10 and A1).
//!
//! The signed line-hex **manifest stays the library's truth**; a reviewable **description**
//! (`artifacts/*.toml`, the same TOML `mycelium wire-check --library` reads) is the input, and this
//! tool derives the one from the other:
//!
//! - [`publish`] stores the description's bytes in the library (content-addressed), builds the
//!   entry — kind, the capability it provides, cost hints, the **signed** footprint — signs it
//!   with the publisher's key, and appends the manifest line. A running librarian picks the
//!   change up on its next reconcile pass.
//! - [`list`] renders a manifest back into the description shape, with the content address and
//!   the signer shown, so a reviewer can read what a line declares.
//! - [`verify`] checks every manifest line: provenance against the trusted publisher keys, the
//!   bytes present in the library and hashing to the entry's address, and — given the
//!   descriptions directory — that each description's bytes still hash to the address the
//!   manifest carries for its capability (a description whose bytes changed under an unchanged
//!   manifest is named). Given a node's unit file ([`UnitTrust`], #1081), it checks each line
//!   against that node's `[hosts]` instead — its trusted publishers and reviewers, and the
//!   publisher bindings (SR5) — and names each line that node would refuse, and each accepted
//!   proposal the unit does not promote, by the rule the node reads.
//!
//! Keys: a publisher's and a reviewer's signing key is a pair, Ed25519 and ML-DSA-65, in the file [`keygen`] writes
//! ([`SigningFile`]). In production it comes from a secret store, never from a unit file (plan D7).

use std::path::Path;

use mycelium::sig::{FleetId, KeyId};
use mycelium::wire_check::ArtifactDescription;
use mycelium::{CapValue, Capability, PairKey};

use crate::artifact::{verify_artifact, ArtifactId, ArtifactKind, ArtifactSource, FsLibrarySource};
use crate::catalog::{
    key_name, AcceptanceStanding, Audience, InstallableEntry, Manifest, PublisherBindings, PublisherStanding, MANIFEST_FILE,
};

/// The artifact kinds by the names a description uses.
pub fn kind_from_name(name: &str) -> Option<ArtifactKind> {
    match name {
        "wasm-component" => Some(ArtifactKind::WasmComponent),
        "blob" => Some(ArtifactKind::Blob),
        _ => None,
    }
}

/// The description name of a kind.
pub fn kind_name(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::WasmComponent => "wasm-component",
        ArtifactKind::Blob => "blob",
    }
}

/// A signing key file: a line `fleet: <64 hex>` when it was made for a fleet, then the two PEM blocks of a pair
/// (`PairKey::to_pem`). The fleet is not secret and signs nothing by itself: it is what `accept` accepts for when it is told no
/// other.
#[derive(Debug)]
pub struct SigningFile {
    pub pair:  PairKey,
    pub fleet: Option<FleetId>,
}

const FLEET_LINE: &str = "fleet: ";

impl SigningFile {
    /// Read a key file's text. Refused by name: a 2.x seed (64 hex characters), a file with one half of the pair, and a
    /// `fleet:` line that is not one fleet id.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bare = text.trim();
        if bare.len() == 64 && bare.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("this is a 2.x seed: a catalogue line is signed by a key pair. Make one with `mycelium-artifact keygen` (deprecations.md §282)".into());
        }
        let pair = PairKey::parse(text.as_bytes()).map_err(|e| e.to_string())?;
        let mut fleets = text.lines().take_while(|l| !l.starts_with("-----BEGIN ")).filter_map(|l| l.strip_prefix(FLEET_LINE));
        let fleet = match (fleets.next(), fleets.next()) {
            (None, _) => None,
            (Some(hex), None) => Some(fleet_from_hex(hex.trim())?),
            _ => return Err("the key file names more than one fleet".into()),
        };
        Ok(Self { pair, fleet })
    }

    /// The file's text: private, to be written for its owner alone.
    pub fn to_text(&self) -> Result<String, String> {
        let fleet = self.fleet.map(|f| format!("{FLEET_LINE}{f}\n")).unwrap_or_default();
        Ok(fleet + &self.pair.to_pem()?)
    }
}

fn fleet_from_hex(hex: &str) -> Result<FleetId, String> {
    let bytes = (hex.len() == 64).then(|| crate::catalog::hex_line(hex)).flatten();
    bytes
        .and_then(|b| b.try_into().ok())
        .and_then(FleetId::from_bytes)
        .ok_or_else(|| format!("{hex:?} is not a fleet id (64 hex characters)"))
}

/// The fleet a `ca-cert.pem` is the CA certificate of.
pub fn fleet_of_ca_file(path: &Path) -> Result<FleetId, String> {
    let pem = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    mycelium::fleet_of_ca_pem(&pem).map_err(|e| format!("{}: {e}", path.display()))
}

/// `mycelium-artifact keygen`: make a pair and write it to `out`, readable by its owner alone. A file already there is
/// refused, not replaced: it may be the only copy of a key. Returns the key's id, which a unit file names.
pub fn keygen(out: &Path, fleet: Option<FleetId>) -> Result<KeyId, String> {
    use std::io::Write;
    let file = SigningFile { pair: PairKey::generate()?, fleet };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut f = options.open(out).map_err(|e| format!("{}: {e}", out.display()))?;
    f.write_all(file.to_text()?.as_bytes()).and_then(|()| f.sync_all()).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(file.pair.id())
}

/// Whom an acceptance is for, from what the reviewer asked and the fleet their key was made for: the fleets named, else any
/// fleet if asked for, else the key's own. With none of the three it is refused: nobody accepts for every fleet by
/// leaving something out.
pub fn audience(named: Vec<FleetId>, any_fleet: bool, own: Option<FleetId>) -> Result<Audience, String> {
    match (named.is_empty(), any_fleet, own) {
        (false, true, _) => Err("--any-fleet and --for exclude each other".into()),
        (false, false, _) => Audience::fleets(named),
        (true, true, _) => Ok(Audience::any_fleet()),
        (true, false, Some(own)) => Audience::fleets([own]),
        (true, false, None) => Err("which fleet is this for? The key names none: pass --for <ca-cert.pem>, or --any-fleet for every fleet that lists this reviewer".into()),
    }
}

/// A publisher's or a reviewer's key as a unit file names it: `pair:<64 hex>`, by the one parser
/// (`mycelium::capability_config::key_id_from_str`).
pub fn publisher_from_str(s: &str) -> Result<KeyId, String> {
    mycelium::capability_config::key_id_from_str(s).map(KeyId::from_bytes)
}

/// What `publish` did.
#[derive(Debug, Clone)]
pub struct PublishOutcome {
    pub artifact:   ArtifactId,
    pub provides:   Capability,
    pub kind:       ArtifactKind,
    pub size_bytes: u64,
    pub signer:     String,
    /// D20: published as a proposal — loads only into a shadow lane until a reviewer accepts it.
    pub proposed:   bool,
    /// When the line stops being good, in Unix milliseconds.
    pub expires_at_ms: u64,
    /// The library held this content already, and its line stands: nothing was signed.
    pub unchanged: bool,
    /// The line it replaced was accepted, and this one is not.
    pub acceptance_dropped: bool,
}

/// What `accept` did.
#[derive(Debug, Clone)]
pub struct AcceptOutcome {
    pub artifact: ArtifactId,
    pub provides: Capability,
    pub signer:   String,
    pub reviewer: String,
    pub audience: Audience,
}

/// Read a description and the bytes it names (relative to the description's directory).
pub fn read_description_and_bytes(description: &Path) -> Result<(ArtifactDescription, Vec<u8>), String> {
    let text = std::fs::read_to_string(description).map_err(|e| format!("{}: {e}", description.display()))?;
    let d = ArtifactDescription::from_toml_str(&text).map_err(|e| format!("{}: {e}", description.display()))?;
    let bytes_rel = d.bytes.as_deref().ok_or_else(|| format!("{}: `bytes` is required to publish", description.display()))?;
    let bytes_path = description.parent().unwrap_or_else(|| Path::new(".")).join(bytes_rel);
    let bytes = std::fs::read(&bytes_path).map_err(|e| format!("{}: {e}", bytes_path.display()))?;
    Ok((d, bytes))
}

/// The entry a description declares for bytes already stored at `artifact`, unsigned.
pub fn build_entry(d: &ArtifactDescription, bytes: &[u8], artifact: ArtifactId) -> Result<InstallableEntry, String> {
    let kind = kind_from_name(&d.kind).ok_or_else(|| format!("unknown artifact kind {:?}", d.kind))?;
    let entry = InstallableEntry::new(d.provides.to_capability(), artifact)
        .with_kind(kind)
        .with_cost(bytes.len() as u64, d.est_install_secs.unwrap_or(0))
        .with_requirements(d.requires.disk_bytes, d.requires.mem_bytes);
    Ok(if d.proposed { entry.as_proposed() } else { entry })
}

/// #1128: why every node refuses `entry` at catalogue load, when it does: its name or its namespace is one the shadow lane
/// keeps for itself. The reason, by the name the node counts it under, and the words.
pub(crate) fn shadow_lane_problem(e: &InstallableEntry) -> Option<(&'static str, String)> {
    let (ns, name) = (&e.provides.namespace, &e.provides.name);
    if crate::catalog::names_the_shadow_lane(name) {
        Some(("shadow_name", format!("{ns}/{name} is a name ending `.shadow`, the shadow lane's: every node refuses it at catalogue load (shadow_name)")))
    } else if crate::catalog::in_a_shadow_namespace(ns) {
        Some(("shadow_namespace", format!("{ns}/{name} is in a namespace ending `.shadow`, where the shadow lane keeps its state: every node refuses it at catalogue load (shadow_namespace)")))
    } else {
        None
    }
}

/// The words for a line that has expired.
pub(crate) fn expired_problem(e: &InstallableEntry) -> String {
    format!("the line expired at {} by this machine's clock: no node installs from it (line_expired); publish it again", utc(e.expires_at_ms))
}

/// The publish step on a manifest in memory, for a directory and a store alike: build the entry for bytes stored at
/// `artifact`, and put its signed line into `m` ([`Manifest::publish_line`]). `expires_in_days` given signs the line anew
/// whatever the manifest holds; `None` keeps an unchanged line, and the span of one it renews.
pub(crate) fn publish_into(
    m: &mut Manifest, d: &ArtifactDescription, bytes: &[u8], artifact: ArtifactId, key: &PairKey, expires_in_days: Option<u32>,
) -> Result<PublishOutcome, String> {
    if expires_in_days == Some(0) {
        return Err("a line good for 0 days would never install: name at least 1".into());
    }
    let entry = build_entry(d, bytes, artifact)?;
    refuse_what_every_node_refuses(&entry)?;
    let line = m.publish_line(entry, key, mycelium::sim_seam::wall_now_ms(), expires_in_days)?;
    Ok(PublishOutcome {
        artifact,
        provides: line.entry.provides,
        kind: line.entry.kind,
        size_bytes: bytes.len() as u64,
        signer: key_name(&key.id()),
        proposed: d.proposed,
        expires_at_ms: line.entry.expires_at_ms,
        unchanged: line.unchanged,
        acceptance_dropped: line.acceptance_dropped,
    })
}

/// What every node refuses whoever signed it is refused here, before a signature or a stored byte: a name or namespace of the
/// shadow lane's (#1128), and one of the substrate's (SR9).
fn refuse_what_every_node_refuses(e: &InstallableEntry) -> Result<(), String> {
    match shadow_lane_problem(e) {
        Some((_, why)) => Err(why),
        None if mycelium::capability::is_reserved_for_the_substrate(&e.provides.namespace, &e.provides.name) => Err(reserved_problem(e)),
        None => Ok(()),
    }
}

fn reserved_problem(e: &InstallableEntry) -> String {
    format!(
        "{}/{} is a substrate namespace or a plumbing mark, which no publisher may provide: every node refuses it reserved_namespace (deprecations.md §235)",
        e.provides.namespace, e.provides.name
    )
}

/// [`accept`] on a manifest in memory, for a directory and a store alike.
pub(crate) fn accept_into(m: &mut Manifest, selector: &str, reviewer: &PairKey, audience: Audience) -> Result<AcceptOutcome, String> {
    let entry = select_entry(m, selector)?.clone();
    let who = format!("{}/{} ({})", entry.provides.namespace, entry.provides.name, &entry.artifact.to_hex()[..12]);
    // An acceptance is over the publisher's line as it stands, and a reviewer cannot make a bad one good.
    if entry.is_signed() && !entry.signer_id().is_some_and(|k| entry.verify_provenance(&[k])) {
        return Err(format!("{who}: the publisher's signature does not verify; the line was altered after signing"));
    }
    if entry.is_signed() && entry.is_expired(mycelium::sim_seam::wall_now_ms()) {
        return Err(format!("{who}: {}", expired_problem(&entry)));
    }
    if entry.acceptance.as_ref().is_some_and(|a| a.audience == audience && a.reviewer_id().is_some_and(|r| r == reviewer.id() && entry.verify_acceptance(&[r]))) {
        return Err(format!("{who} is already accepted by this reviewer for {audience}"));
    }
    // One that does not verify is nobody's, and is replaced.
    let other = entry.acceptance.as_ref().and_then(|a| Some((a, a.reviewer_id()?))).filter(|(_, r)| *r != reviewer.id() && entry.verify_acceptance(&[*r]));
    if let Some((a, by)) = other {
        return Err(format!(
            "{who} is already accepted by {} for {}, and a line carries one acceptance: to take it off, the publisher signs the line anew (publish --expires-in-days)",
            key_name(&by), a.audience
        ));
    }
    let accepted = entry.accepted_by(reviewer, audience.clone())?;
    let out = AcceptOutcome {
        artifact: accepted.artifact,
        provides: accepted.provides.clone(),
        signer: accepted.signer_id().map(|k| key_name(&k)).unwrap_or_default(),
        reviewer: key_name(&reviewer.id()),
        audience,
    };
    m.upsert(accepted);
    Ok(out)
}

/// Unix milliseconds as `YYYY-MM-DD HH:MM UTC`.
pub fn utc(ms: u64) -> String {
    let (days, minute) = (ms / 86_400_000, ms / 60_000 % 1440);
    // Civil from days (H. Hinnant), for days since 1970.
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", minute / 60, minute % 60)
}

/// Find the one manifest entry `selector` names: a content address (full or a hex prefix of at
/// least 12 characters) or `ns/name`. Ambiguity is refused by name, never resolved by luck.
pub fn select_entry<'a>(m: &'a Manifest, selector: &str) -> Result<&'a InstallableEntry, String> {
    let matches: Vec<&InstallableEntry> = if let Some((ns, name)) = selector.split_once('/') {
        m.entries().iter().filter(|e| e.provides.namespace.as_ref() == ns && e.provides.name.as_ref() == name).collect()
    } else {
        if selector.len() < 12 || !selector.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("{selector:?}: name an entry as ns/name or by at least 12 hex characters of its content address"));
        }
        let sel = selector.to_ascii_lowercase();
        m.entries().iter().filter(|e| e.artifact.to_hex().starts_with(&sel)).collect()
    };
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("{selector:?}: no manifest entry matches")),
        many => Err(format!(
            "{selector:?} names {} entries ({}); use the content address",
            many.len(),
            many.iter().map(|e| e.artifact.to_hex()[..12].to_string()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// D20's review step: a reviewer accepts the proposed entry `selector` names, for the fleets `audience` names
/// ([`audience`]), and the manifest line is rewritten in place (same KV key, so the librarian republishes it as an overwrite;
/// the publisher's signature is untouched). The same reviewer may accept again for other fleets, which replaces their
/// acceptance. Refused by name when the entry is not a proposal, is unsigned, altered or expired, or carries another
/// reviewer's acceptance.
pub fn accept(library: &Path, selector: &str, reviewer: &PairKey, audience: Audience) -> Result<AcceptOutcome, String> {
    let path = library.join(MANIFEST_FILE);
    let mut m = Manifest::load(&path).map_err(|e| format!("manifest: {e}"))?;
    let out = accept_into(&mut m, selector, reviewer, audience)?;
    m.save(&path).map_err(|e| format!("manifest: {e}"))?;
    Ok(out)
}

/// Store the description's bytes, build and sign the entry, append the manifest line. The line is good for
/// `expires_in_days` from now; `None`: for as long as the line it renews, and [`DEFAULT_LINE_DAYS`](crate::DEFAULT_LINE_DAYS) for a new one.
pub fn publish(description: &Path, library: &Path, key: &PairKey, expires_in_days: Option<u32>) -> Result<PublishOutcome, String> {
    let (d, bytes) = read_description_and_bytes(description)?;
    // What refuses the line refuses it before its bytes are stored: a 2.x manifest, a shadow-lane name.
    let path = library.join(MANIFEST_FILE);
    let mut m = Manifest::load(&path).map_err(|e| format!("manifest: {e}"))?;
    let out = publish_into(&mut m, &d, &bytes, ArtifactId::of(&bytes), key, expires_in_days)?;
    let lib = FsLibrarySource::open(library).map_err(|e| format!("{}: {e}", library.display()))?;
    lib.store(&bytes).map_err(|e| format!("store: {e}"))?;
    m.save(&path).map_err(|e| format!("manifest: {e}"))?;
    Ok(out)
}

/// A TOML basic string (ER21, R19 list keys): `"` and `\` escaped, every control character as TOML spells it.
/// Rust's `{:?}` is not TOML: it writes `\u{1b}` and escapes printable non-ASCII, which TOML reads otherwise or
/// refuses.
fn toml_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A TOML key: bare when TOML allows it bare (`A-Za-z0-9_-`), a quoted basic string otherwise.
fn toml_key(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        k.to_string()
    } else {
        toml_string(k)
    }
}

fn toml_value(v: &CapValue) -> String {
    match v {
        CapValue::Text(s) => toml_string(s),
        CapValue::Integer(n) => n.to_string(),
        CapValue::Float(f) if f.is_nan() => "nan".to_string(),
        CapValue::Float(f) if f.is_infinite() => if *f > 0.0 { "inf".to_string() } else { "-inf".to_string() },
        CapValue::Float(f) => format!("{f:?}"),
        CapValue::Bool(b) => b.to_string(),
        CapValue::Version([a, b, c]) => format!("{{ version = \"{a}.{b}.{c}\" }}"),
    }
}

/// Render one entry in the description shape, headed by what the description cannot carry:
/// the content address, the size, and the signer.
pub fn render_entry(e: &InstallableEntry) -> String {
    let mut out = String::new();
    let signer = e.signer_id().map_or("unsigned".to_string(), |k| key_name(&k));
    let now = mycelium::sim_seam::wall_now_ms();
    let good = match e.expires_at_ms {
        _ if e.is_expired(now) => format!(" — EXPIRED {}", utc(e.expires_at_ms)),
        0 => String::new(),
        at if e.is_due_for_renewal(now) => format!(" — expires {}, publish it again", utc(at)),
        at => format!(" — expires {}", utc(at)),
    };
    let status = match (&e.proposed, &e.acceptance) {
        (false, _) => String::new(),
        (true, None) => " — proposed (shadow lane only until accepted)".to_string(),
        (true, Some(a)) => {
            format!(" — proposed, accepted by {} for {}", a.reviewer_id().map(|r| key_name(&r)).unwrap_or_default(), a.audience)
        }
    };
    out.push_str(&format!("# artifact {} — {} B — {}{status}{good}\n", e.artifact.to_hex(), e.size_bytes, signer));
    out.push_str(&format!("kind = {}\n", toml_string(kind_name(e.kind))));
    if e.proposed {
        out.push_str("proposed = true\n");
    }
    out.push_str(&format!("est_install_secs = {}\n", e.est_install_secs));
    out.push_str("\n[provides]\n");
    out.push_str(&format!("ns = {}\nname = {}\n", toml_string(&e.provides.namespace), toml_string(&e.provides.name)));
    if let Some(sid) = &e.provides.schema_id {
        out.push_str(&format!("schema_id = {}\n", toml_string(sid)));
    }
    if !e.provides.attributes.is_empty() {
        out.push_str("\n[provides.attrs]\n");
        for (k, v) in &e.provides.attributes {
            out.push_str(&format!("{} = {}\n", toml_key(k), toml_value(v)));
        }
    }
    out.push_str("\n[requires]\n");
    out.push_str(&format!("disk_bytes = {}\nmem_bytes = {}\n", e.requires.disk_bytes, e.requires.mem_bytes));
    out
}

/// The whole manifest in the description shape, one block per entry, blank-line separated.
pub fn list(library: &Path) -> Result<String, String> {
    // A path with no manifest is refused, as `verify` refuses it (#862's review, N2): a mistyped path printed nothing.
    let m = Manifest::load_present(&library.join(MANIFEST_FILE))
        .map_err(|e| format!("manifest: {e}"))?
        .ok_or_else(|| format!("{}: no manifest here — not a library (publish into it first)", library.display()))?;
    Ok(m.entries().iter().map(render_entry).collect::<Vec<_>>().join("\n"))
}

/// What `verify` found: every problem names its line and its reason.
#[derive(Debug, Clone, Default)]
pub struct VerifyReport {
    pub checked:  usize,
    pub problems: Vec<String>,
    /// What is not wrong and will be: each line that expires within thirty days.
    pub notes:    Vec<String>,
}

/// D20's acceptance check for one entry, shared by the directory and store verifiers: a forged
/// acceptance (a signature that does not verify under the reviewer it names) is always a problem;
/// a reviewer outside `reviewers` is one when the list is given, and an acceptance for other fleets when `fleet` is.
pub fn acceptance_problem(e: &InstallableEntry, reviewers: &[KeyId], fleet: Option<&FleetId>) -> Option<String> {
    let a = e.acceptance.as_ref()?;
    let id = a.reviewer_id();
    let named = id.map(|k| key_name(&k)).unwrap_or_default();
    let Some(id) = id.filter(|id| e.verify_acceptance(&[*id])) else {
        return Some(format!("acceptance by {named} does not verify — forged, or the entry changed under it"));
    };
    if !reviewers.is_empty() && !reviewers.contains(&id) {
        return Some(format!("accepted by {named}, who is not a listed reviewer"));
    }
    if fleet.is_some() && !a.audience.is_for(fleet) {
        return Some(format!("accepted by {named} for {}, not for this fleet: it stays in the shadow lane here (acceptance_not_for_this_fleet)", a.audience));
    }
    None
}

/// One node's trust, as its unit file's `[hosts]` states it (#1081): the trusted publishers, the trusted reviewers and
/// the publisher bindings (SR5, `[hosts].publisher_namespaces`). `verify --unit` reads a node's own promise, the file the
/// stem reads at start, not a list typed beside it: a library makes no promise about any node, so whether a line
/// installs is a question about one node's unit. Built only from a unit's text, by
/// [`from_unit_str`](Self::from_unit_str) (the caller reads the file, so the library reads no file of its own), so every value is one a stem would start with: a literal could, say, leave
/// the trusted list empty and skip provenance.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct UnitTrust {
    trusted:         Vec<KeyId>,
    reviewers:       Vec<KeyId>,
    bindings:        PublisherBindings,
    accept_unsigned: bool,
}

impl UnitTrust {
    /// Read a unit file's text through `NodeCapabilityConfig::from_toml_str` — so it is validated as a stem validates it
    /// at start — and take its `[hosts]`. A unit with no `[hosts]` is refused: it hosts nothing, so no line installs.
    pub fn from_unit_str(text: &str) -> Result<Self, String> {
        let cfg = mycelium::NodeCapabilityConfig::from_toml_str(text).map_err(|e| e.to_string())?;
        let h = cfg.hosts.as_ref().ok_or("the unit has no [hosts] table: it hosts no artifact, so verify has no node to check against")?;
        let keys = |field: &str, list: &[String]| {
            list.iter().map(|s| publisher_from_str(s).map_err(|e| format!("hosts.{field}: {e}"))).collect::<Result<Vec<_>, _>>()
        };
        Ok(Self {
            trusted:         keys("trusted_publishers", &h.trusted_publishers)?,
            reviewers:       keys("trusted_reviewers", &h.trusted_reviewers)?,
            bindings:        PublisherBindings::from_hosts(h)?,
            accept_unsigned: h.accept_unsigned,
        })
    }

    /// `[hosts].trusted_publishers`.
    pub fn trusted(&self) -> &[KeyId] {
        &self.trusted
    }

    /// `[hosts].trusted_reviewers` (empty: a proposal never loads for real on this node).
    pub fn reviewers(&self) -> &[KeyId] {
        &self.reviewers
    }

    /// `[hosts].publisher_namespaces`.
    pub fn bindings(&self) -> &PublisherBindings {
        &self.bindings
    }

    /// `[hosts].accept_unsigned`: no trusted key, so neither provenance nor a binding is read.
    pub fn accept_unsigned(&self) -> bool {
        self.accept_unsigned
    }

    /// What the unit says about every line, before any is read: an unsigned-accepting unit reads no binding, and a
    /// trusted key with no binding provides nothing (as a stem warns at start).
    pub fn notes(&self) -> Vec<String> {
        if self.trusted.is_empty() && self.accept_unsigned {
            return vec!["this unit sets accept_unsigned: it installs unsigned lines, so neither provenance nor a publisher binding is read".into()];
        }
        self.bindings
            .unbound(&self.trusted)
            .map(|k| format!("{} is trusted with no [hosts].publisher_namespaces binding: every line it signs is refused namespace_not_bound here (deprecations.md §243)", key_name(k)))
            .collect()
    }

    /// What this node does with `e` that `verify` would otherwise report `ok`. **Whatever the provenance result**, since
    /// every node refuses these for every publisher, signed or not, at most one of, in the order a node reads them: a
    /// name or a namespace ending `.shadow`, which the catalogue refuses at load (`shadow_name`, `shadow_namespace`:
    /// `names_the_shadow_lane` and `in_a_shadow_namespace`, `InstallableCatalog::from_kv`'s reasons); a line in a
    /// substrate namespace or naming a plumbing mark, refused `reserved_namespace` (SR9, ahead of the binding, as the doors
    /// order it). Otherwise, only on a line whose provenance verified (`provenance_ok`: the signer is then the key, not a
    /// claim), a signer bound elsewhere or nowhere is refused `namespace_not_bound` ([`PublisherStanding::refuses_install`],
    /// the provisioner's rule); an untrusted line gets no binding problem, since provenance already named it. And, for any
    /// line, an accepted proposal the unit does not promote ([`InstallableEntry::is_loadable`] under its reviewers).
    fn line_problems(&self, e: &InstallableEntry, provenance_ok: bool, fleet: Option<&FleetId>) -> Vec<String> {
        let mut out = Vec::new();
        if let Some((_, why)) = shadow_lane_problem(e) {
            out.push(why);
        } else if mycelium::capability::is_reserved_for_the_substrate(&e.provides.namespace, &e.provides.name) {
            out.push(reserved_problem(e));
        } else if provenance_ok && !self.trusted.is_empty() {
            let standing = self.bindings.standing(&self.trusted, e);
            if standing.refuses_install(e) {
                let key = e.signer_id().map(|k| key_name(&k)).unwrap_or_default();
                out.push(match standing {
                    PublisherStanding::NotBound => {
                        let bound: Vec<String> = e
                            .signer_id()
                            .and_then(|k| self.bindings.patterns(&k))
                            .unwrap_or_default()
                            .iter()
                            .map(ToString::to_string)
                            .collect();
                        format!(
                            "{key} is bound by this unit to {} ([hosts].publisher_namespaces), not to {}/{}: refused namespace_not_bound",
                            bound.join(", "),
                            e.provides.namespace,
                            e.provides.name
                        )
                    }
                    _ => format!(
                        "{key} has no binding in this unit's [hosts].publisher_namespaces, so it may provide no namespace there, not {}/{}: refused namespace_not_bound (deprecations.md §243)",
                        e.provides.namespace, e.provides.name
                    ),
                });
            }
        }
        // Read without the audience when the caller names no fleet: a unit file does not say which fleet its node is of.
        let refused = matches!(e.acceptance_standing(&self.reviewers, fleet), AcceptanceStanding::NotAccepted);
        if e.acceptance.is_some() && acceptance_problem(e, &self.reviewers, fleet).is_none() && refused {
            out.push("an accepted proposal this unit does not promote: no key in its trusted_reviewers accepted it, so it does not load for real here".into());
        }
        out
    }
}

/// The line `verify` says of an entry that is good and will not be for long.
pub(crate) fn renewal_note(e: &InstallableEntry) -> Option<String> {
    let due = e.is_due_for_renewal(mycelium::sim_seam::wall_now_ms());
    due.then(|| format!("expires {}: publish it again{}", utc(e.expires_at_ms), if e.proposed { ", and have it accepted again" } else { "" }))
}

/// The problems of one manifest line that are not about its bytes, shared by the directory and store verifiers:
/// provenance against `trusted` (when given), the acceptance against `reviewers`, and — given a unit — what that node
/// refuses ([`UnitTrust`]; its own trusted keys and reviewers are then the ones read).
pub(crate) fn line_problems(
    e: &InstallableEntry, trusted: &[KeyId], reviewers: &[KeyId], fleet: Option<&FleetId>, unit: Option<&UnitTrust>,
) -> Vec<String> {
    let (trusted, reviewers) = match unit {
        Some(u) => (u.trusted.as_slice(), u.reviewers.as_slice()),
        None => (trusted, reviewers),
    };
    let mut out = Vec::new();
    let provenance_ok = trusted.is_empty() || e.verify_provenance(trusted);
    if !provenance_ok {
        out.push("provenance does not verify against any trusted publisher".to_string());
    }
    if let Some(p) = acceptance_problem(e, reviewers, fleet) {
        out.push(p);
    }
    if e.is_expired(mycelium::sim_seam::wall_now_ms()) {
        out.push(expired_problem(e));
    }
    if let Some(u) = unit {
        out.extend(u.line_problems(e, provenance_ok, fleet));
    }
    out
}

/// Check every manifest line: provenance against `trusted` (when given), bytes present and
/// hashing to the address, a forged acceptance always and an unlisted reviewer against
/// `reviewers` (when given), a line that has expired, one accepted for other fleets than `fleet` (when
/// given); and, given `descriptions`, that each description's bytes still hash
/// to the address the manifest carries for its capability. A path with no manifest is refused, not reported as a
/// library of zero lines, and nothing is created there. It reads no node's publisher bindings: [`verify_against_unit`]
/// does.
pub fn verify(
    library: &Path,
    trusted: &[KeyId],
    reviewers: &[KeyId],
    fleet: Option<&FleetId>,
    descriptions: Option<&Path>,
) -> Result<VerifyReport, String> {
    verify_lines(library, trusted, reviewers, fleet, None, descriptions)
}

/// [`verify`] against one node's unit (#1081): the trusted keys and reviewers are the unit's, and each line the node
/// would refuse — `reserved_namespace`, `namespace_not_bound` under its publisher bindings — or keep in the shadow lane
/// is named as a problem ([`UnitTrust`]).
pub fn verify_against_unit(library: &Path, unit: &UnitTrust, fleet: Option<&FleetId>, descriptions: Option<&Path>) -> Result<VerifyReport, String> {
    verify_lines(library, &[], &[], fleet, Some(unit), descriptions)
}

fn verify_lines(
    library: &Path,
    trusted: &[KeyId],
    reviewers: &[KeyId],
    fleet: Option<&FleetId>,
    unit: Option<&UnitTrust>,
    descriptions: Option<&Path>,
) -> Result<VerifyReport, String> {
    // A path with no manifest holds no library: refused by name, before `FsLibrarySource::open` (which creates the
    // directory) — a mistyped path read `verified 0 manifest line(s): ok` (found building ER47).
    let path = library.join(MANIFEST_FILE);
    let m = Manifest::load_present(&path)
        .map_err(|e| format!("manifest: {e}"))?
        .ok_or_else(|| format!("{}: no manifest here — not a library (publish into it first)", library.display()))?;
    let lib = FsLibrarySource::open(library).map_err(|e| format!("{}: {e}", library.display()))?;
    let mut r = VerifyReport::default();
    for (i, e) in m.entries().iter().enumerate() {
        r.checked += 1;
        let who = format!("line {} ({}/{}, {})", i + 1, e.provides.namespace, e.provides.name, &e.artifact.to_hex()[..12]);
        r.problems.extend(line_problems(e, trusted, reviewers, fleet, unit).into_iter().map(|p| format!("{who}: {p}")));
        r.notes.extend(renewal_note(e).map(|n| format!("{who}: {n}")));
        match lib.fetch(&e.artifact) {
            None => r.problems.push(format!("{who}: bytes are not in the library")),
            Some(bytes) => {
                if let Err(err) = verify_artifact(&bytes, &e.artifact) {
                    r.problems.push(format!("{who}: {err}"));
                } else if let Err(why) = e.size_agrees(bytes.len() as u64) {
                    r.problems.push(format!("{who}: {why}"));
                }
            }
        }
    }
    if let Some(dir) = descriptions {
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect();
        files.sort();
        for path in files {
            let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let d = ArtifactDescription::from_toml_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            let Some(bytes_rel) = d.bytes.as_deref() else { continue };
            let bytes_path = path.parent().unwrap_or_else(|| Path::new(".")).join(bytes_rel);
            let Ok(bytes) = std::fs::read(&bytes_path) else {
                r.problems.push(format!("{}: bytes at {} cannot be read", path.display(), bytes_path.display()));
                continue;
            };
            let now = ArtifactId::of(&bytes);
            let cap = d.provides.to_capability();
            // ER21 (R19): the newest row for the capability — the manifest's last, as a version bump appends one — not
            // the oldest, which failed every description after the first bump.
            match m.entries().iter().rev().find(|e| e.provides.namespace == cap.namespace && e.provides.name == cap.name) {
                None => r.problems.push(format!("{}: {}/{} is not in the manifest — publish it", path.display(), cap.namespace, cap.name)),
                Some(e) if e.artifact != now => r.problems.push(format!(
                    "{}: bytes changed under an unchanged manifest — the manifest names {} and the description's bytes hash to {}; publish again",
                    path.display(), &e.artifact.to_hex()[..12], &now.to_hex()[..12]
                )),
                Some(_) => {}
            }
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "mycelium-tools-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const DESCRIPTION: &str = r#"
kind = "wasm-component"
bytes = "optimizer.wasm"
est_install_secs = 1

[provides]
ns = "route"
name = "optimize"
schema_id = "route.optimize.v1"
  [provides.attrs]
  engine = { version = "1.4.0" }
  region = "north"
  slots = 4

[requires]
disk_bytes = 0
mem_bytes = 67108864
"#;

    /// The first example's scaffold (`templates/seed-library`) carries a catalogue line for the sample component the release
    /// publishes, and nobody has signed it: the reader sees it refused, and signs. A rebuilt component needs the line anew.
    #[test]
    fn the_seed_library_scaffold_names_the_sample_component_and_nobody_signed_it() {
        let bytes = include_bytes!("../tests/fixtures/seeds_lookup_component.wasm");
        let d = ArtifactDescription::from_toml_str(include_str!("../../templates/seed-library/seeds-lookup.toml")).unwrap();
        let entry = build_entry(&d, bytes, ArtifactId::of(bytes)).unwrap();
        assert!(!entry.is_signed());
        assert_eq!(Manifest::from_entries(vec![entry]).render(), include_str!("../../templates/seed-library/library/manifest"));
    }

    /// A1's exit gate, first half: `list` of a manifest written by `publish` reproduces the
    /// description — the same kind, capability, attributes and footprint parse back.
    /// `list` of a path with no manifest is refused, as `verify` is (#862's review, N2): a mistyped directory printed
    /// nothing, exit 0. Seen failing first: `Ok("")`.
    #[test]
    fn list_of_a_path_with_no_manifest_is_refused() {
        let dir = scratch("list-missing");
        let e = list(&dir.join("no-such-library")).expect_err("no manifest is no library to list");
        assert!(e.contains("no manifest"), "{e}");
        assert!(!dir.join("no-such-library").exists(), "list creates nothing");
    }

    #[test]
    fn list_of_a_published_manifest_reproduces_the_description() {
        let dir = scratch("roundtrip");
        std::fs::write(dir.join("optimizer.toml"), DESCRIPTION).unwrap();
        std::fs::write(dir.join("optimizer.wasm"), b"pretend component bytes").unwrap();
        let lib = dir.join("library");
        let key = PairKey::for_demo(0xab);

        let out = publish(&dir.join("optimizer.toml"), &lib, &key, None).unwrap();
        assert_eq!(out.kind, ArtifactKind::WasmComponent);
        assert_eq!(out.size_bytes, 23);
        assert!(out.signer.starts_with("pair:"));
        assert!(lib.join(out.artifact.to_hex()).exists(), "bytes stored content-addressed");

        let listed = list(&lib).unwrap();
        assert!(listed.contains(&format!("# artifact {} — 23 B — {}", out.artifact.to_hex(), out.signer)), "{listed}");
        let back = ArtifactDescription::from_toml_str(&listed).expect("the listing parses as a description");
        let want = ArtifactDescription::from_toml_str(DESCRIPTION).unwrap();
        assert_eq!(back.kind, want.kind);
        assert_eq!(back.provides.to_capability(), want.provides.to_capability(), "capability, schema and attributes round-trip");
        assert_eq!(back.requires, want.requires);
        assert_eq!(back.est_install_secs, want.est_install_secs);

        // Publishing again with the same bytes is idempotent: one line, one blob.
        publish(&dir.join("optimizer.toml"), &lib, &key, None).unwrap();
        assert_eq!(Manifest::load(&lib.join(MANIFEST_FILE)).unwrap().entries().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A1's exit gate, second half: a description whose bytes changed under an unchanged
    /// manifest fails `verify` by name; so does an untrusted signer and a missing blob.
    /// `verify` of a path that holds no library is refused, and creates nothing (found building ER47: a mistyped
    /// library path printed `verified 0 manifest line(s): ok`, exit 0, and left an empty directory behind). Seen
    /// failing first: `Ok` with `checked == 0`, and the directory created.
    #[test]
    fn verify_of_a_path_with_no_manifest_is_refused_and_creates_nothing() {
        let dir = scratch("verify-missing");
        let missing = dir.join("no-such-library");
        let e = verify(&missing, &[], &[], None, None).expect_err("no manifest is no library to verify");
        assert!(e.contains("no manifest"), "{e}");
        assert!(!missing.exists(), "verify creates nothing");
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        assert!(verify(&dir.join("empty"), &[], &[], None, None).is_err(), "an empty directory is not a library either");
    }

    #[test]
    fn verify_names_changed_bytes_untrusted_signers_and_missing_blobs() {
        let dir = scratch("verify");
        let descriptions = dir.join("artifacts");
        std::fs::create_dir_all(&descriptions).unwrap();
        std::fs::write(descriptions.join("optimizer.toml"), DESCRIPTION).unwrap();
        std::fs::write(descriptions.join("optimizer.wasm"), b"v1 bytes").unwrap();
        let lib = dir.join("library");
        let key = PairKey::for_demo(0xcd);
        let trusted = key.id();
        let out = publish(&descriptions.join("optimizer.toml"), &lib, &key, None).unwrap();

        let r = verify(&lib, &[trusted], &[], None, Some(&descriptions)).unwrap();
        assert_eq!(r.checked, 1);
        assert!(r.problems.is_empty(), "{:?}", r.problems);

        // The bytes change; the manifest did not.
        std::fs::write(descriptions.join("optimizer.wasm"), b"v2 bytes").unwrap();
        let r = verify(&lib, &[trusted], &[], None, Some(&descriptions)).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("bytes changed under an unchanged manifest"), "{}", r.problems[0]);

        // An untrusted publisher.
        let other = PairKey::for_demo(0xef).id();
        let r = verify(&lib, &[other], &[], None, None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("provenance does not verify")), "{:?}", r.problems);

        // The blob goes missing.
        std::fs::remove_file(lib.join(out.artifact.to_hex())).unwrap();
        let r = verify(&lib, &[trusted], &[], None, None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("not in the library")), "{:?}", r.problems);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ER21 (R19 list keys): **`list` writes TOML a description reader parses back**, whatever the keys and strings
    /// hold. Seen failing first: an attribute key with a space was written bare, and a text value with a control
    /// character as Rust's `\u{1b}` — neither is TOML.
    #[test]
    fn list_escapes_keys_and_strings_as_toml() {
        let cap = Capability::new("route", "opt \"imiser\"")
            .with("context window", CapValue::Text("a \u{1b} b \\ \"q\" é\n".into()))
            .with("plain_key", CapValue::Float(f64::INFINITY));
        let e = InstallableEntry::new(cap.clone(), ArtifactId::of(b"x"));
        let rendered = render_entry(&e);
        let back = ArtifactDescription::from_toml_str(&rendered).unwrap_or_else(|err| panic!("{err}:\n{rendered}"));
        assert_eq!(back.provides.to_capability(), cap, "{rendered}");
    }

    /// ER21 (R19 description verification): **`verify --descriptions` checks a description against the newest row of
    /// its capability.** After a version bump the manifest holds two rows for `route/optimize`; the description's
    /// bytes are the newer one's. Seen failing first: verify read the oldest row and reported "bytes changed".
    #[test]
    fn verify_reads_the_newest_row_for_a_capability() {
        let dir = scratch("newest");
        let descriptions = dir.join("artifacts");
        std::fs::create_dir_all(&descriptions).unwrap();
        std::fs::write(descriptions.join("optimizer.toml"), DESCRIPTION).unwrap();
        let lib = dir.join("library");
        let key = PairKey::for_demo(0xcd);
        for bytes in [b"v1 bytes".as_slice(), b"v2 bytes"] {
            std::fs::write(descriptions.join("optimizer.wasm"), bytes).unwrap();
            publish(&descriptions.join("optimizer.toml"), &lib, &key, None).unwrap();
        }
        assert_eq!(Manifest::load(&lib.join(MANIFEST_FILE)).unwrap().entries().len(), 2, "two versions, two rows");
        let r = verify(&lib, &[key.id()], &[], None, Some(&descriptions)).unwrap();
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// REVIEW (ER21): a rollback — publish v1, v2, then v1 again — leaves v1's row in place (upsert keeps position),
    /// so "the newest row" (the manifest's last) is v2 and verify reports v1's description as changed.
    #[test]
    fn review_verify_after_a_rollback_republish() {
        let dir = scratch("rollback");
        let descriptions = dir.join("artifacts");
        std::fs::create_dir_all(&descriptions).unwrap();
        std::fs::write(descriptions.join("optimizer.toml"), DESCRIPTION).unwrap();
        let lib = dir.join("library");
        let key = PairKey::for_demo(0xcd);
        for bytes in [b"v1 bytes".as_slice(), b"v2 bytes", b"v1 bytes"] {
            std::fs::write(descriptions.join("optimizer.wasm"), bytes).unwrap();
            publish(&descriptions.join("optimizer.toml"), &lib, &key, None).unwrap();
        }
        let r = verify(&lib, &[key.id()], &[], None, Some(&descriptions)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(r.problems.is_empty(), "REVIEW rollback: {:?}", r.problems);
    }

    /// ER21 (R20 damaged blob): **a republish repairs a damaged blob** rather than answer success over it. Seen
    /// failing first: the truncated file stayed, because `path.exists()` was the whole check.
    #[test]
    fn a_republish_replaces_a_damaged_blob() {
        let dir = scratch("damaged");
        std::fs::write(dir.join("optimizer.toml"), DESCRIPTION).unwrap();
        std::fs::write(dir.join("optimizer.wasm"), b"pretend component bytes").unwrap();
        let lib = dir.join("library");
        let key = PairKey::for_demo(0xab);
        let out = publish(&dir.join("optimizer.toml"), &lib, &key, None).unwrap();
        let blob = lib.join(out.artifact.to_hex());
        for damage in [b"pretend".as_slice(), b"PRETEND component bytes"] {
            std::fs::write(&blob, damage).unwrap();
            publish(&dir.join("optimizer.toml"), &lib, &key, None).unwrap();
            assert_eq!(std::fs::read(&blob).unwrap(), b"pretend component bytes", "the damaged blob ({} B) is replaced", damage.len());
        }
        assert!(verify(&lib, &[key.id()], &[], None, None).unwrap().problems.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_and_kinds_are_parsed_by_name() {
        assert_eq!(publisher_from_str(&format!("pair:{}", "01".repeat(32))).unwrap(), KeyId::from_bytes([1u8; 32]));
        assert!(publisher_from_str("rsa:00").unwrap_err().contains("pair:<64 hex>"));
        assert_eq!(kind_from_name("blob"), Some(ArtifactKind::Blob));
        assert_eq!(kind_from_name("native"), None);
        assert_eq!(kind_name(ArtifactKind::WasmComponent), "wasm-component");
    }
}

/// #1081: `verify` against a node's unit reads that node's `[hosts]` — its publisher bindings (SR5) first of all — and
/// names each line the node refuses, by the rule the node reads.
#[cfg(test)]
mod unit_tests {
    use super::*;
    use mycelium::PairKey;

    fn scratch(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "mycelium-tools-unit-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn key(seed: u8) -> PairKey {
        PairKey::for_demo(seed)
    }

    fn named(k: &PairKey) -> String {
        key_name(&k.id())
    }

    /// A unit trusting `trusted`, binding each of `bound` to its patterns, with `reviewers`.
    fn unit(trusted: &[&PairKey], bound: &[(&PairKey, &[&str])], reviewers: &[&PairKey]) -> UnitTrust {
        let list = |ks: &[&PairKey]| ks.iter().map(|k| format!("\"{}\"", named(k))).collect::<Vec<_>>().join(", ");
        let mut text = format!(
            "[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [{}]\ntrusted_reviewers = [{}]\n[hosts.publisher_namespaces]\n",
            list(trusted),
            list(reviewers)
        );
        for (k, patterns) in bound {
            let p = patterns.iter().map(|p| format!("\"{p}\"")).collect::<Vec<_>>().join(", ");
            text.push_str(&format!("\"{}\" = [{p}]\n", named(k)));
        }
        UnitTrust::from_unit_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    /// A library of one line providing `ns/name`, signed by `publisher` (a proposal when `proposed`).
    fn library(tag: &str, ns: &str, name: &str, publisher: &PairKey, proposed: bool) -> std::path::PathBuf {
        let dir = scratch(tag);
        std::fs::write(dir.join("c.wasm"), format!("bytes of {ns}/{name}")).unwrap();
        std::fs::write(
            dir.join("c.toml"),
            format!("kind = \"wasm-component\"\nproposed = {proposed}\nbytes = \"c.wasm\"\n[provides]\nns = \"{ns}\"\nname = \"{name}\"\n"),
        )
        .unwrap();
        let lib = dir.join("library");
        // Past `publish`, which refuses a name every node refuses: a library another tool wrote can still hold one.
        let (d, bytes) = read_description_and_bytes(&dir.join("c.toml")).unwrap();
        let artifact = FsLibrarySource::open(&lib).unwrap().store(&bytes).unwrap();
        let mut m = Manifest::default();
        m.publish_line(build_entry(&d, &bytes, artifact).unwrap(), publisher, mycelium::sim_seam::wall_now_ms(), Some(90)).unwrap();
        m.save(&lib.join(MANIFEST_FILE)).unwrap();
        lib
    }

    /// The fail-first case of #1081: a line signed by a trusted key the unit binds to other namespaces is `ok` to
    /// `verify` (provenance only) and refused `namespace_not_bound` by a node with the unit. Seen failing first: with
    /// `UnitTrust::line_problems`' binding branch planted out (`if false`), `verify_against_unit` reported no problem.
    #[test]
    fn a_line_its_signer_is_not_bound_to_is_named_namespace_not_bound() {
        let a = key(41);
        let lib = library("not-bound", "route", "optimize", &a, false);
        let r = verify(&lib, &[a.id()], &[], None, None).unwrap();
        assert!(r.problems.is_empty(), "provenance alone verifies: {:?}", r.problems);

        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["text"])], &[]), None, None).unwrap();
        assert_eq!(r.checked, 1);
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        let p = &r.problems[0];
        assert!(p.contains("namespace_not_bound") && p.contains("bound by this unit to text") && p.contains("route/optimize"), "{p}");
    }

    /// #1060's half: a trusted key the unit binds nowhere provides nothing — its line is named, and the unit's notes name
    /// the key. Seen failing first with the same plant: no problem.
    #[test]
    fn a_line_of_a_trusted_key_bound_nowhere_is_named_namespace_not_bound() {
        let (a, b) = (key(42), key(43));
        let lib = library("unbound", "route", "optimize", &a, false);
        let u = unit(&[&a, &b], &[(&b, &["route"])], &[]);
        let r = verify_against_unit(&lib, &u, None, None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("has no binding") && r.problems[0].contains("§243"), "{}", r.problems[0]);
        let notes = u.notes();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains(&named(&a)), "{notes:?}");
    }

    /// Control: a line bound at either grain — its namespace, or its `ns/name` — is `ok`. Seen failing first against a
    /// plant that names every trusted line refused (`if standing.refuses_install(e) || true`).
    #[test]
    fn a_fully_bound_line_is_ok() {
        let a = key(44);
        let lib = library("bound", "route", "optimize", &a, false);
        for patterns in [&["route"][..], &["text", "route/optimize"][..]] {
            let u = unit(&[&a], &[(&a, patterns)], &[]);
            let r = verify_against_unit(&lib, &u, None, None).unwrap();
            assert!(r.problems.is_empty(), "{patterns:?}: {:?}", r.problems);
            assert!(u.notes().is_empty(), "{:?}", u.notes());
        }
    }

    /// Control: the binding is read only on a line whose provenance verified — on an untrusted line, or one whose signer
    /// field claims a trusted key its signature does not verify under, the signer is a claim, and provenance is the one
    /// problem named. Seen failing first against a plant that passes `provenance_ok = true`: the forged line got a second
    /// problem, `namespace_not_bound`, under the key it only claimed.
    #[test]
    fn an_unverified_line_gets_the_provenance_problem_only() {
        let (a, b) = (key(45), key(46));
        let lib = library("untrusted", "route", "optimize", &a, false);
        let r = verify_against_unit(&lib, &unit(&[&b], &[(&b, &["route"])], &[]), None, None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("provenance does not verify"), "{}", r.problems[0]);

        let path = lib.join(MANIFEST_FILE);
        let mut m = Manifest::load(&path).unwrap();
        let mut e = m.entries()[0].clone();
        e.signature = vec![9u8; e.signature.len()];
        m.upsert(e);
        m.save(&path).unwrap();
        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["text"])], &[]), None, None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("provenance does not verify"), "{}", r.problems[0]);
    }

    /// SR9 under `--unit`: a line naming a plumbing mark is refused `reserved_namespace` by every node, whatever its
    /// bindings — the refusal named ahead of the binding, as the doors order it. Without a unit, `verify` keeps its
    /// meaning (no exit-code change). Seen failing first with the reserved branch planted out: no problem.
    #[test]
    fn a_reserved_line_is_named_reserved_namespace_under_a_unit() {
        let a = key(47);
        let lib = library("reserved", "route", "orders.primary", &a, false);
        assert!(verify(&lib, &[a.id()], &[], None, None).unwrap().problems.is_empty());
        // The signer is bound elsewhere (`text`), so the binding would refuse it too: exactly one problem, the reserved
        // one, pins the order (review round 1, L3).
        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["text"])], &[]), None, None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("reserved_namespace") && !r.problems[0].contains("namespace_not_bound"), "{}", r.problems[0]);
    }

    /// Review round 1, M1: a line named for the shadow lane — a name or a namespace ending `.shadow` — is refused by every
    /// node at catalogue load (`InstallableCatalog::from_kv`), whatever its bindings, so it is named by from_kv's reason,
    /// not `ok` against a unit that binds it and not `namespace_not_bound` against one that binds it elsewhere. `publish`
    /// refuses such a line (#1128). Seen failing first with the two shadow branches planted out: against the unit
    /// that binds it, `route/optimize.shadow` reported no problem.
    #[test]
    fn a_line_named_for_the_shadow_lane_is_named_by_the_catalogues_reason() {
        let a = key(52);
        for (ns, name, reason) in [("route", "optimize.shadow", "shadow_name"), ("route.shadow", "optimize", "shadow_namespace")] {
            let lib = library("shadow-name", ns, name, &a, false);
            assert!(verify(&lib, &[a.id()], &[], None, None).unwrap().problems.is_empty());
            for patterns in [&[ns][..], &["text"][..]] {
                let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, patterns)], &[]), None, None).unwrap();
                assert_eq!(r.problems.len(), 1, "{ns}/{name} bound to {patterns:?}: {:?}", r.problems);
                assert!(r.problems[0].contains(reason) && !r.problems[0].contains("namespace_not_bound"), "{}", r.problems[0]);
            }
        }
    }

    /// Critique amendment: a unit with no `trusted_reviewers` promotes no proposal — an accepted line stays in the shadow
    /// lane there, where `verify` with no `--reviewer` reads an empty list as "any reviewer". Seen failing first with
    /// the shadow-lane check planted out: no problem.
    #[test]
    fn an_accepted_proposal_no_unit_reviewer_promotes_is_named() {
        let (a, reviewer) = (key(48), key(49));
        let lib = library("shadow", "route", "optimize", &a, true);
        accept(&lib, "route/optimize", &reviewer, Audience::any_fleet()).unwrap();
        assert!(verify(&lib, &[a.id()], &[], None, None).unwrap().problems.is_empty());

        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["route"])], &[]), None, None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("does not promote"), "{}", r.problems[0]);
        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["route"])], &[&reviewer]), None, None).unwrap();
        assert!(r.problems.is_empty(), "{:?}", r.problems);
    }

    /// The unit is read through `NodeCapabilityConfig::from_toml_str`, so it is validated as a stem validates it: a
    /// binding for a key outside `trusted_publishers` is refused, and so is a unit with no `[hosts]`. An unsigned-accepting
    /// unit reads no binding, and says so.
    #[test]
    fn the_unit_is_read_as_a_stem_reads_it() {
        let (a, b) = (key(50), key(51));
        let text = format!(
            "[hosts]\nkinds = [\"wasm-component\"]\ntrusted_publishers = [\"{}\"]\n[hosts.publisher_namespaces]\n\"{}\" = [\"text\"]\n",
            named(&a),
            named(&b)
        );
        let e = UnitTrust::from_unit_str(&text).unwrap_err();
        assert!(e.contains("not in hosts.trusted_publishers"), "{e}");
        let e = UnitTrust::from_unit_str("[[capability]]\nns = \"text\"\nname = \"echo\"\n").unwrap_err();
        assert!(e.contains("no [hosts]"), "{e}");

        let open = UnitTrust::from_unit_str("[hosts]\nkinds = [\"wasm-component\"]\naccept_unsigned = true\n").unwrap();
        assert!(open.notes().iter().any(|n| n.contains("accept_unsigned")), "{:?}", open.notes());
        let lib = library("open", "route", "optimize", &a, false);
        assert!(verify_against_unit(&lib, &open, None, None).unwrap().problems.is_empty());
    }
}

#[cfg(test)]
mod d20_tests {
    use super::*;
    use mycelium::PairKey;

    fn scratch(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "mycelium-tools-d20-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_proposed_description_publishes_a_proposal_that_accept_promotes_and_verify_checks() {
        let dir = scratch("accept");
        let lib = dir.join("library");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(dir.join("opt.wasm"), b"pretend component").unwrap();
        std::fs::write(
            dir.join("opt.toml"),
            "kind = \"wasm-component\"\nproposed = true\nbytes = \"opt.wasm\"\n[provides]\nns = \"route\"\nname = \"optimize\"\n",
        )
        .unwrap();
        let publisher = PairKey::for_demo(21);
        let reviewer = PairKey::for_demo(22);
        let stranger = PairKey::for_demo(23);
        let reviewers = [reviewer.id()];

        let out = publish(&dir.join("opt.toml"), &lib, &publisher, None).unwrap();
        assert!(out.proposed);
        let listed = list(&lib).unwrap();
        assert!(listed.contains("proposed (shadow lane only until accepted)") && listed.contains("proposed = true"), "{listed}");
        let m = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert!(!m.entries()[0].is_loadable(&reviewers, None));

        // A stranger's acceptance is a problem verify names; the entry stays unloadable.
        let mut forged = m.clone();
        let e = forged.entries()[0].clone().accepted_by(&stranger, Audience::any_fleet()).unwrap();
        forged.upsert(e);
        forged.save(&lib.join(MANIFEST_FILE)).unwrap();
        let r = verify(&lib, &[], &reviewers, None, None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("not a listed reviewer")), "{:?}", r.problems);
        assert!(!Manifest::load(&lib.join(MANIFEST_FILE)).unwrap().entries()[0].is_loadable(&reviewers, None));
        m.save(&lib.join(MANIFEST_FILE)).unwrap();

        // A forged signature under the reviewer's name.
        let mut forged = m.clone();
        let mut e = forged.entries()[0].clone();
        e.acceptance = Some(crate::catalog::Acceptance { audience: Audience::any_fleet(), reviewer: reviewer.secret().public().as_bytes().to_vec(), signature: vec![9u8; e.signature.len()] });
        forged.upsert(e);
        forged.save(&lib.join(MANIFEST_FILE)).unwrap();
        let r = verify(&lib, &[], &[], None, None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("does not verify")), "{:?}", r.problems);
        m.save(&lib.join(MANIFEST_FILE)).unwrap();

        // The real acceptance, by ns/name, then by address prefix (already accepted → refused).
        let acc = accept(&lib, "route/optimize", &reviewer, Audience::any_fleet()).unwrap();
        assert_eq!(acc.reviewer, key_name(&reviewer.id()));
        let m2 = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert_eq!(m2.entries().len(), 1, "rewritten in place");
        assert!(m2.entries()[0].is_loadable(&reviewers, None));
        assert!(m2.entries()[0].verify_provenance(&[publisher.id()]));
        assert!(verify(&lib, &[publisher.id()], &reviewers, None, None).unwrap().problems.is_empty());
        let err = accept(&lib, &out.artifact.to_hex()[..12], &reviewer, Audience::any_fleet()).unwrap_err();
        assert!(err.contains("already accepted"), "{err}");
        assert!(list(&lib).unwrap().contains("accepted by pair:"));
        // ER21 (R19 publish retry): re-running the publish of the same signed content keeps the review — the
        // acceptance is verified again over the new entry and carried. Seen failing first: the row was replaced by an
        // un-accepted one. Changed bytes are a new row that needs its own review.
        publish(&dir.join("opt.toml"), &lib, &publisher, None).unwrap();
        let m3 = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert_eq!(m3.entries().len(), 1);
        assert!(m3.entries()[0].is_loadable(&reviewers, None), "a republish of the same content undid the review");
        std::fs::write(dir.join("opt.wasm"), b"other component").unwrap();
        publish(&dir.join("opt.toml"), &lib, &publisher, None).unwrap();
        let m4 = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert!(m4.entries().iter().any(|e| e.acceptance.is_none() && e.artifact != out.artifact), "new bytes, no acceptance");
        std::fs::write(dir.join("opt.wasm"), b"pretend component").unwrap();
        // Selectors refused by name.
        assert!(select_entry(&m2, "abc").unwrap_err().contains("at least 12 hex"));
        assert!(select_entry(&m2, "route/nothing").unwrap_err().contains("no manifest entry"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What a catalogue line signed by a key pair changes for the tool (`deprecations.md` §282).
#[cfg(test)]
mod pair_line_tests {
    use super::*;

    const DAY_MS: u64 = 86_400_000;

    struct Lib(std::path::PathBuf);

    impl Drop for Lib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Lib {
        fn new(tag: &str) -> Self {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let d = std::env::temp_dir().join(format!("mycelium-pair-line-{tag}-{}-{}", std::process::id(), SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("b.bin"), b"bytes").unwrap();
            Lib(d)
        }
        fn describe(&self, ns: &str, name: &str, proposed: bool) -> std::path::PathBuf {
            let path = self.0.join("a.toml");
            std::fs::write(&path, format!("kind = \"blob\"\nproposed = {proposed}\nbytes = \"b.bin\"\n[provides]\nns = \"{ns}\"\nname = \"{name}\"\n")).unwrap();
            path
        }
        fn library(&self) -> std::path::PathBuf {
            self.0.join("library")
        }
        fn manifest(&self) -> Manifest {
            Manifest::load(&self.library().join(MANIFEST_FILE)).unwrap()
        }
        fn write(&self, m: &Manifest) {
            m.save(&self.library().join(MANIFEST_FILE)).unwrap();
        }
    }

    fn fleet(n: u8) -> FleetId {
        FleetId::from_bytes([n; 32]).unwrap()
    }

    /// #1128: `publish` refuses what every node refuses, by the name a node counts it under, before a byte is stored.
    #[test]
    fn publish_refuses_a_name_every_node_refuses() {
        let l = Lib::new("names");
        for (ns, name, reason) in [("llm", "w.shadow", "shadow_name"), ("llm.shadow", "w", "shadow_namespace"), ("schedule", "nightly", "reserved_namespace")] {
            let e = publish(&l.describe(ns, name, false), &l.library(), &PairKey::for_demo(7), None).unwrap_err();
            assert!(e.contains(reason), "{e}");
        }
        assert!(!l.library().exists(), "nothing was stored");
    }

    /// #1130: every spelling the one parser refuses is refused here too, and none is sliced inside a character.
    #[test]
    fn a_key_out_of_form_is_refused_and_never_panics() {
        for s in [format!("pair:\u{20ac}{}", "a".repeat(61)), format!("pair:+f{}", "ab".repeat(31)), format!(" pair:{}", "ab".repeat(32)), "pair:".into(), String::new()] {
            assert!(publisher_from_str(&s).is_err(), "{s:?}");
        }
        let old = publisher_from_str(&format!("ed25519:{}", "ab".repeat(32))).unwrap_err();
        assert!(old.contains("mycelium-artifact keygen") && old.contains("§282"), "{old}");
    }

    #[test]
    fn keygen_writes_a_private_file_once_and_it_reads_back() {
        let l = Lib::new("keygen");
        let path = l.0.join("reviewer.key");
        let id = keygen(&path, Some(fleet(3))).unwrap();
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
        let text = std::fs::read_to_string(&path).unwrap();
        let back = SigningFile::parse(&text).unwrap();
        assert_eq!((back.pair.id(), back.fleet), (id, Some(fleet(3))));
        assert!(keygen(&path, None).is_err(), "a key is never written over");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);

        let bare = SigningFile { pair: PairKey::for_demo(1), fleet: None }.to_text().unwrap();
        assert_eq!(SigningFile::parse(&bare).unwrap().fleet, None);
        assert!(SigningFile::parse(&format!("fleet: {}\nfleet: {}\n{bare}", fleet(1), fleet(2))).unwrap_err().contains("more than one fleet"));
        assert!(SigningFile::parse(&format!("fleet: abc\n{bare}")).unwrap_err().contains("not a fleet id"));
        let seed = SigningFile::parse(&"42".repeat(32)).unwrap_err();
        assert!(seed.contains("2.x seed") && seed.contains("keygen"), "{seed}");
    }

    /// Nobody accepts for every fleet by leaving something out.
    #[test]
    fn an_audience_is_the_keys_fleet_unless_the_reviewer_says_otherwise() {
        assert_eq!(audience(vec![], false, Some(fleet(1))).unwrap(), Audience::fleets([fleet(1)]).unwrap());
        assert_eq!(audience(vec![fleet(2)], false, Some(fleet(1))).unwrap(), Audience::fleets([fleet(2)]).unwrap(), "named instead of, not beside");
        assert_eq!(audience(vec![], true, Some(fleet(1))).unwrap(), Audience::any_fleet());
        let e = audience(vec![], false, None).unwrap_err();
        assert!(e.contains("--for") && e.contains("--any-fleet"), "{e}");
        assert!(audience(vec![fleet(2)], true, None).is_err());
    }

    /// The same content published again keeps its line, its review with it; near its expiry, or when asked, it is signed anew,
    /// numbered later, and the review goes.
    #[test]
    fn a_republish_keeps_a_good_line_and_renews_one_that_is_running_out() {
        let l = Lib::new("renew");
        let (d, key, reviewer) = (l.describe("llm", "w", true), PairKey::for_demo(7), PairKey::for_demo(8));
        let first = publish(&d, &l.library(), &key, None).unwrap();
        assert!(!first.unchanged);
        accept(&l.library(), "llm/w", &reviewer, Audience::any_fleet()).unwrap();
        let accepted = l.manifest();
        let again = publish(&d, &l.library(), &key, None).unwrap();
        assert!(again.unchanged && !again.acceptance_dropped);
        assert_eq!(l.manifest(), accepted, "the line and its review stand");

        // Asked for: signed anew.
        let asked = publish(&d, &l.library(), &key, Some(20)).unwrap();
        assert!(!asked.unchanged && asked.acceptance_dropped);
        assert!(l.manifest().entries()[0].sequence > accepted.entries()[0].sequence);
        assert!(publish(&d, &l.library(), &key, None).unwrap().unchanged, "a 20-day line is good for ten days yet");
        // Fifteen days left of a year is inside the thirty: `verify` and `list` say so, and a plain publish renews.
        const DAY: u64 = 86_400_000;
        let mut old = Manifest::new();
        old.publish_line(l.manifest().entries()[0].clone(), &key, mycelium::sim_seam::wall_now_ms() - 350 * DAY, Some(365)).unwrap();
        old.save(&l.library().join(MANIFEST_FILE)).unwrap();
        let r = verify(&l.library(), &[key.id()], &[], None, None).unwrap();
        assert!(r.problems.is_empty() && r.notes.len() == 1 && r.notes[0].contains("publish it again"), "{r:?}");
        assert!(list(&l.library()).unwrap().contains("publish it again"));
        let renewed = publish(&d, &l.library(), &key, None).unwrap();
        assert!(!renewed.unchanged && renewed.expires_at_ms > asked.expires_at_ms);
        assert!(verify(&l.library(), &[key.id()], &[], None, None).unwrap().notes.is_empty());

        // Another key publishes the same content: its own line, not the first key's.
        let other = PairKey::for_demo(9);
        publish(&d, &l.library(), &other, None).unwrap();
        assert!(l.manifest().entries()[0].verify_provenance(&[other.id()]));
        assert!(publish(&d, &l.library(), &key, Some(0)).is_err(), "good for no day");
    }

    /// A line numbered ahead of this clock still counts on.
    #[test]
    fn a_later_line_has_a_higher_sequence_whatever_the_clock_says() {
        let l = Lib::new("sequence");
        let (d, key) = (l.describe("llm", "w", false), PairKey::for_demo(7));
        publish(&d, &l.library(), &key, None).unwrap();
        let ahead = u64::MAX / 2;
        let e = l.manifest().entries()[0].clone();
        let expires = e.expires_at_ms;
        l.write(&Manifest::from_entries(vec![e.with_validity(ahead, 1, expires).signed_by(&key).unwrap()]));
        std::fs::write(l.0.join("b.bin"), b"another build").unwrap();
        publish(&d, &l.library(), &key, None).unwrap();
        assert_eq!(l.manifest().entries()[1].sequence, ahead + 1);
    }

    #[test]
    fn an_expired_line_is_named_and_cannot_be_accepted() {
        let l = Lib::new("expired");
        let (d, key) = (l.describe("llm", "w", true), PairKey::for_demo(7));
        publish(&d, &l.library(), &key, None).unwrap();
        let now = mycelium::sim_seam::wall_now_ms();
        l.write(&Manifest::from_entries(vec![l.manifest().entries()[0].clone().with_validity(1, 1, now - DAY_MS).signed_by(&key).unwrap()]));
        let r = verify(&l.library(), &[key.id()], &[], None, None).unwrap();
        assert!(r.problems.len() == 1 && r.problems[0].contains("line_expired"), "{r:?}");
        assert!(list(&l.library()).unwrap().contains("EXPIRED"));
        assert!(accept(&l.library(), "llm/w", &PairKey::for_demo(8), Audience::any_fleet()).unwrap_err().contains("line_expired"));
        assert!(!publish(&d, &l.library(), &key, None).unwrap().unchanged, "and publishing it again renews it");
    }

    #[test]
    fn accept_refuses_an_altered_line_and_verify_reads_the_fleet() {
        let l = Lib::new("accept");
        let (d, key, reviewer) = (l.describe("llm", "w", true), PairKey::for_demo(7), PairKey::for_demo(8));
        publish(&d, &l.library(), &key, None).unwrap();
        let good = l.manifest();
        let mut bad = good.entries()[0].clone();
        bad.requires.mem_bytes += 1;
        l.write(&Manifest::from_entries(vec![bad]));
        assert!(accept(&l.library(), "llm/w", &reviewer, Audience::any_fleet()).unwrap_err().contains("does not verify"));

        l.write(&good);
        accept(&l.library(), "llm/w", &reviewer, Audience::fleets([fleet(1)]).unwrap()).unwrap();
        let problems = |f: Option<&FleetId>| verify(&l.library(), &[key.id()], &[reviewer.id()], f, None).unwrap().problems;
        assert!(problems(None).is_empty() && problems(Some(&fleet(1))).is_empty());
        assert!(problems(Some(&fleet(2)))[0].contains("acceptance_not_for_this_fleet"));
        // The same reviewer accepts again for more fleets; another's acceptance is not replaced.
        accept(&l.library(), "llm/w", &reviewer, Audience::fleets([fleet(2), fleet(1)]).unwrap()).unwrap();
        assert!(problems(Some(&fleet(2))).is_empty());
        assert!(accept(&l.library(), "llm/w", &PairKey::for_demo(9), Audience::any_fleet()).unwrap_err().contains("carries one acceptance"));
        // One that does not verify stands in nobody's way.
        let mut m = l.manifest();
        let mut e = m.entries()[0].clone();
        e.acceptance.as_mut().unwrap().signature.fill(0);
        m.upsert(e);
        l.write(&m);
        accept(&l.library(), "llm/w", &PairKey::for_demo(9), Audience::any_fleet()).unwrap();
    }

    /// A line whose size is not the artifact's is refused by the tool as by a host.
    #[test]
    fn verify_names_a_size_that_is_not_the_artifacts() {
        let l = Lib::new("size");
        let key = PairKey::for_demo(7);
        publish(&l.describe("llm", "w", false), &l.library(), &key, None).unwrap();
        let e = l.manifest().entries()[0].clone().with_cost(6, 0).signed_by(&key).unwrap();
        l.write(&Manifest::from_entries(vec![e]));
        let r = verify(&l.library(), &[key.id()], &[], None, None).unwrap();
        assert!(r.problems.len() == 1 && r.problems[0].contains("says 6 bytes"), "{r:?}");
    }

    /// A 2.x manifest is refused with what to do, by every verb, and left as it is.
    #[test]
    fn a_2x_manifest_is_refused_with_what_to_do() {
        let l = Lib::new("old");
        let d = l.describe("llm", "w", false);
        std::fs::create_dir_all(l.library()).unwrap();
        let path = l.library().join(MANIFEST_FILE);
        for version in ["01", "02"] {
            let old = format!("{version}{}\n", "00".repeat(80));
            std::fs::write(&path, &old).unwrap();
            let refused = [
                publish(&d, &l.library(), &PairKey::for_demo(7), None).unwrap_err(),
                list(&l.library()).unwrap_err(),
                verify(&l.library(), &[], &[], None, None).unwrap_err(),
                accept(&l.library(), "llm/w", &PairKey::for_demo(8), Audience::any_fleet()).unwrap_err(),
            ];
            for e in refused {
                assert!(e.contains("2.x line") && e.contains("keygen"), "{e}");
            }
            assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        }
    }

    /// The key files the examples sign with are the pairs `PairKey::for_demo` makes, which their drivers sign with too, and the
    /// units, the compose file and the reference name them by the ids they have.
    #[test]
    fn the_examples_name_the_keys_they_sign_with() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
        let ids = [("publisher", 0x42), ("agent", 0x43), ("reviewer", 0x44)].map(|(name, n)| {
            let (want, path) = (PairKey::for_demo(n).id(), format!("examples/units/keys/{name}.pem"));
            let got = SigningFile::parse(&read(&path)).unwrap_or_else(|e| panic!("{path}: {e}")).pair.id();
            assert_eq!(got, want, "{path}");
            key_name(&want)
        });
        let named = |text: &str| -> Vec<String> {
            text.split("pair:").skip(1).map(|t| t.chars().take_while(char::is_ascii_hexdigit).collect::<String>()).filter(|h| h.len() == 64).map(|h| format!("pair:{h}")).collect()
        };
        for file in [
            "examples/units/provisioning/provider-a.toml", "examples/units/provisioning/provider-b.toml", "examples/units/provisioning/provider-c.toml",
            "examples/units/catalog/installer.toml", "examples/units/catalog/late.toml", "examples/units/mcp_toolgrowth/tool-host.toml",
            "examples/units/model_deploy/model-host.toml", "examples/units/reheal_deploy/origin.toml", "examples/units/reheal_deploy/survivor.toml",
            "examples/units/llm_agent/n-0.toml", "examples/units/llm_agent/n-1.toml", "examples/units/llm_agent/n-2.toml",
            "docker/docker-compose.stem-examples.yml", "docs/reference/unit-file.md", "tests/fixtures/units/coop/depot-a.toml", "tests/fixtures/units/coop/depot-b.toml",
        ] {
            let named = named(&read(file));
            assert!(!named.is_empty() && named.iter().all(|k| ids.contains(k)), "{file} names {named:?}, and the keys are {ids:?}");
        }
    }

    #[test]
    fn a_time_is_written_as_a_date() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(951_782_400_000), "2000-02-29 00:00 UTC");
        assert_eq!(utc(1_798_761_599_999), "2026-12-31 23:59 UTC");
    }
}
