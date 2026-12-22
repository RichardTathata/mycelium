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
//! Keys: a publisher's signing key is a 32-byte Ed25519 seed as 64 hex characters (the form the
//! repository's federation fixtures use); [`signing_key_from_hex`] parses it. In production the
//! seed comes from a secret store, never from a unit file (plan D7).

use std::path::Path;

use ed25519_dalek::SigningKey;
use mycelium::wire_check::ArtifactDescription;
use mycelium::{CapValue, Capability};

use crate::artifact::{verify_artifact, ArtifactId, ArtifactKind, ArtifactSource, FsLibrarySource};
use crate::catalog::{InstallableEntry, Manifest, PublisherBindings, PublisherStanding, MANIFEST_FILE};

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

/// A 32-byte seed as 64 hex characters (surrounding whitespace ignored).
pub fn signing_key_from_hex(text: &str) -> Result<SigningKey, String> {
    let hex = text.trim();
    if hex.len() != 64 {
        return Err(format!("a signing key is 64 hex characters (a 32-byte seed); got {}", hex.len()));
    }
    let mut seed = [0u8; 32];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| "a signing key is hex".to_string())?;
    }
    Ok(SigningKey::from_bytes(&seed))
}

/// A verifying key as `ed25519:<64 hex>`.
pub fn publisher_from_str(s: &str) -> Result<[u8; 32], String> {
    let hex = s.strip_prefix("ed25519:").ok_or_else(|| format!("{s:?} must be ed25519:<64 hex>"))?;
    if hex.len() != 64 {
        return Err(format!("{s:?} must carry 64 hex characters"));
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| format!("{s:?} is not hex"))?;
    }
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
}

/// What `accept` did.
#[derive(Debug, Clone)]
pub struct AcceptOutcome {
    pub artifact: ArtifactId,
    pub provides: Capability,
    pub signer:   String,
    pub reviewer: String,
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

/// The signed entry a description declares for bytes already stored at `artifact`.
pub fn build_entry(d: &ArtifactDescription, bytes: &[u8], artifact: ArtifactId, key: &SigningKey) -> Result<InstallableEntry, String> {
    let kind = kind_from_name(&d.kind).ok_or_else(|| format!("unknown artifact kind {:?}", d.kind))?;
    let entry = InstallableEntry::new(d.provides.to_capability(), artifact)
        .with_kind(kind)
        .with_cost(bytes.len() as u64, d.est_install_secs.unwrap_or(0))
        .with_requirements(d.requires.disk_bytes, d.requires.mem_bytes);
    let entry = if d.proposed { entry.as_proposed() } else { entry };
    Ok(entry.signed_by(key))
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

/// D20's review step: a reviewer accepts the proposed entry `selector` names, and the manifest
/// line is rewritten in place (same KV key, so the librarian republishes it as an overwrite and
/// the signer scoping still holds — the publisher's signature is untouched). Refused by name when
/// the entry is not a proposal, is unsigned, or is already accepted.
pub fn accept(library: &Path, selector: &str, reviewer: &SigningKey) -> Result<AcceptOutcome, String> {
    let path = library.join(MANIFEST_FILE);
    let mut m = Manifest::load(&path).map_err(|e| format!("manifest: {e}"))?;
    let entry = select_entry(&m, selector)?.clone();
    if entry.acceptance.is_some() {
        return Err(format!("{}/{} ({}) is already accepted", entry.provides.namespace, entry.provides.name, &entry.artifact.to_hex()[..12]));
    }
    let accepted = entry.accepted_by(reviewer)?;
    let out = AcceptOutcome {
        artifact: accepted.artifact,
        provides: accepted.provides.clone(),
        signer: format!("ed25519:{}", hex(&accepted.signer)),
        reviewer: format!("ed25519:{}", hex(&reviewer.verifying_key().to_bytes())),
    };
    m.upsert(accepted);
    m.save(&path).map_err(|e| format!("manifest: {e}"))?;
    Ok(out)
}

/// Store the description's bytes, build and sign the entry, append the manifest line.
pub fn publish(description: &Path, library: &Path, key: &SigningKey) -> Result<PublishOutcome, String> {
    let (d, bytes) = read_description_and_bytes(description)?;
    let lib = FsLibrarySource::open(library).map_err(|e| format!("{}: {e}", library.display()))?;
    let artifact = lib.store(&bytes).map_err(|e| format!("store: {e}"))?;
    let entry = build_entry(&d, &bytes, artifact, key)?;
    let (provides, kind) = (entry.provides.clone(), entry.kind);
    // ER21: a republish of the same signed content keeps a reviewer's verified acceptance (`upsert_republished`).
    let path = library.join(MANIFEST_FILE);
    let mut m = Manifest::load(&path).map_err(|e| format!("manifest: {e}"))?;
    m.upsert_republished(entry);
    m.save(&path).map_err(|e| format!("manifest: {e}"))?;
    Ok(PublishOutcome {
        artifact,
        provides,
        kind,
        size_bytes: bytes.len() as u64,
        signer: format!("ed25519:{}", hex(&key.verifying_key().to_bytes())),
        proposed: d.proposed,
    })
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
    let signer = if e.signer.is_empty() { "unsigned".to_string() } else { format!("ed25519:{}", hex(&e.signer)) };
    let status = match (&e.proposed, &e.acceptance) {
        (false, _) => String::new(),
        (true, None) => " — proposed (shadow lane only until accepted)".to_string(),
        (true, Some(a)) => format!(" — proposed, accepted by ed25519:{}", hex(&a.reviewer)),
    };
    out.push_str(&format!("# artifact {} — {} B — {}{status}\n", e.artifact.to_hex(), e.size_bytes, signer));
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
}

/// D20's acceptance check for one entry, shared by the directory and store verifiers: a forged
/// acceptance (a signature that does not verify under the reviewer it names) is always a problem;
/// a reviewer outside `reviewers` is one when the list is given.
pub fn acceptance_problem(e: &InstallableEntry, reviewers: &[[u8; 32]]) -> Option<String> {
    let a = e.acceptance.as_ref()?;
    let named = format!("ed25519:{}", hex(&a.reviewer));
    if !e.verify_acceptance(&[a.reviewer]) {
        return Some(format!("acceptance by {named} does not verify — forged, or the entry changed under it"));
    }
    if !reviewers.is_empty() && !reviewers.contains(&a.reviewer) {
        return Some(format!("accepted by {named}, who is not a listed reviewer"));
    }
    None
}

/// One node's trust, as its unit file's `[hosts]` states it (#1081): the trusted publishers, the trusted reviewers and
/// the publisher bindings (SR5, `[hosts].publisher_namespaces`). `verify --unit` reads a node's own promise, the file the
/// stem reads at start, not a list typed beside it: a library makes no promise about any node, so whether a line
/// installs is a question about one node's unit. Built only from a unit, by [`from_unit_str`](Self::from_unit_str) or
/// [`from_unit_file`](Self::from_unit_file), so every value is one a stem would start with: a literal could, say, leave
/// the trusted list empty and skip provenance.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct UnitTrust {
    trusted:         Vec<[u8; 32]>,
    reviewers:       Vec<[u8; 32]>,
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

    /// [`from_unit_str`](Self::from_unit_str) of the file at `path`.
    pub fn from_unit_file(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_unit_str(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// `[hosts].trusted_publishers`.
    pub fn trusted(&self) -> &[[u8; 32]] {
        &self.trusted
    }

    /// `[hosts].trusted_reviewers` (empty: a proposal never loads for real on this node).
    pub fn reviewers(&self) -> &[[u8; 32]] {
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
            .map(|k| format!("ed25519:{} is trusted with no [hosts].publisher_namespaces binding: every line it signs is refused namespace_not_bound here (deprecations.md §243)", hex(k)))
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
    fn line_problems(&self, e: &InstallableEntry, provenance_ok: bool) -> Vec<String> {
        let mut out = Vec::new();
        if crate::catalog::names_the_shadow_lane(&e.provides.name) {
            out.push(format!(
                "{}/{} is a name ending `.shadow`, the shadow lane's: every node refuses it at catalogue load (shadow_name)",
                e.provides.namespace, e.provides.name
            ));
        } else if crate::catalog::in_a_shadow_namespace(&e.provides.namespace) {
            out.push(format!(
                "{}/{} is in a namespace ending `.shadow`, where the shadow lane keeps its state: every node refuses it at catalogue load (shadow_namespace)",
                e.provides.namespace, e.provides.name
            ));
        } else if mycelium::capability::is_reserved_for_the_substrate(&e.provides.namespace, &e.provides.name) {
            out.push(format!(
                "{}/{} is a substrate namespace or a plumbing mark, which no publisher may provide: every node refuses it reserved_namespace (deprecations.md §235)",
                e.provides.namespace, e.provides.name
            ));
        } else if provenance_ok && !self.trusted.is_empty() {
            let standing = self.bindings.standing(&self.trusted, e);
            if standing.refuses_install(e) {
                let key = format!("ed25519:{}", hex(&e.signer));
                out.push(match standing {
                    PublisherStanding::NotBound => {
                        let bound: Vec<String> = e
                            .signer
                            .as_slice()
                            .try_into()
                            .ok()
                            .and_then(|k: [u8; 32]| self.bindings.patterns(&k))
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
        if e.acceptance.is_some() && acceptance_problem(e, &self.reviewers).is_none() && !e.is_loadable(&self.reviewers) {
            out.push("an accepted proposal this unit does not promote: no key in its trusted_reviewers accepted it, so it does not load for real here".into());
        }
        out
    }
}

/// The problems of one manifest line that are not about its bytes, shared by the directory and store verifiers:
/// provenance against `trusted` (when given), the acceptance against `reviewers`, and — given a unit — what that node
/// refuses ([`UnitTrust`]; its own trusted keys and reviewers are then the ones read).
pub(crate) fn line_problems(e: &InstallableEntry, trusted: &[[u8; 32]], reviewers: &[[u8; 32]], unit: Option<&UnitTrust>) -> Vec<String> {
    let (trusted, reviewers) = match unit {
        Some(u) => (u.trusted.as_slice(), u.reviewers.as_slice()),
        None => (trusted, reviewers),
    };
    let mut out = Vec::new();
    let provenance_ok = trusted.is_empty() || e.verify_provenance(trusted);
    if !provenance_ok {
        out.push("provenance does not verify against any trusted publisher".to_string());
    }
    if let Some(p) = acceptance_problem(e, reviewers) {
        out.push(p);
    }
    if let Some(u) = unit {
        out.extend(u.line_problems(e, provenance_ok));
    }
    out
}

/// Check every manifest line: provenance against `trusted` (when given), bytes present and
/// hashing to the address, a forged acceptance always and an unlisted reviewer against
/// `reviewers` (when given); and, given `descriptions`, that each description's bytes still hash
/// to the address the manifest carries for its capability. A path with no manifest is refused, not reported as a
/// library of zero lines, and nothing is created there. It reads no node's publisher bindings: [`verify_against_unit`]
/// does.
pub fn verify(
    library: &Path,
    trusted: &[[u8; 32]],
    reviewers: &[[u8; 32]],
    descriptions: Option<&Path>,
) -> Result<VerifyReport, String> {
    verify_lines(library, trusted, reviewers, None, descriptions)
}

/// [`verify`] against one node's unit (#1081): the trusted keys and reviewers are the unit's, and each line the node
/// would refuse — `reserved_namespace`, `namespace_not_bound` under its publisher bindings — or keep in the shadow lane
/// is named as a problem ([`UnitTrust`]).
pub fn verify_against_unit(library: &Path, unit: &UnitTrust, descriptions: Option<&Path>) -> Result<VerifyReport, String> {
    verify_lines(library, &[], &[], Some(unit), descriptions)
}

fn verify_lines(
    library: &Path,
    trusted: &[[u8; 32]],
    reviewers: &[[u8; 32]],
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
        r.problems.extend(line_problems(e, trusted, reviewers, unit).into_iter().map(|p| format!("{who}: {p}")));
        match lib.fetch(&e.artifact) {
            None => r.problems.push(format!("{who}: bytes are not in the library")),
            Some(bytes) => {
                if let Err(err) = verify_artifact(&bytes, &e.artifact) {
                    r.problems.push(format!("{who}: {err}"));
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
        let key = signing_key_from_hex(&"ab".repeat(32)).unwrap();

        let out = publish(&dir.join("optimizer.toml"), &lib, &key).unwrap();
        assert_eq!(out.kind, ArtifactKind::WasmComponent);
        assert_eq!(out.size_bytes, 23);
        assert!(out.signer.starts_with("ed25519:"));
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
        publish(&dir.join("optimizer.toml"), &lib, &key).unwrap();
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
        let e = verify(&missing, &[], &[], None).expect_err("no manifest is no library to verify");
        assert!(e.contains("no manifest"), "{e}");
        assert!(!missing.exists(), "verify creates nothing");
        std::fs::create_dir_all(dir.join("empty")).unwrap();
        assert!(verify(&dir.join("empty"), &[], &[], None).is_err(), "an empty directory is not a library either");
    }

    #[test]
    fn verify_names_changed_bytes_untrusted_signers_and_missing_blobs() {
        let dir = scratch("verify");
        let descriptions = dir.join("artifacts");
        std::fs::create_dir_all(&descriptions).unwrap();
        std::fs::write(descriptions.join("optimizer.toml"), DESCRIPTION).unwrap();
        std::fs::write(descriptions.join("optimizer.wasm"), b"v1 bytes").unwrap();
        let lib = dir.join("library");
        let key = signing_key_from_hex(&"cd".repeat(32)).unwrap();
        let trusted = key.verifying_key().to_bytes();
        let out = publish(&descriptions.join("optimizer.toml"), &lib, &key).unwrap();

        let r = verify(&lib, &[trusted], &[], Some(&descriptions)).unwrap();
        assert_eq!(r.checked, 1);
        assert!(r.problems.is_empty(), "{:?}", r.problems);

        // The bytes change; the manifest did not.
        std::fs::write(descriptions.join("optimizer.wasm"), b"v2 bytes").unwrap();
        let r = verify(&lib, &[trusted], &[], Some(&descriptions)).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("bytes changed under an unchanged manifest"), "{}", r.problems[0]);

        // An untrusted publisher.
        let other = signing_key_from_hex(&"ef".repeat(32)).unwrap().verifying_key().to_bytes();
        let r = verify(&lib, &[other], &[], None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("provenance does not verify")), "{:?}", r.problems);

        // The blob goes missing.
        std::fs::remove_file(lib.join(out.artifact.to_hex())).unwrap();
        let r = verify(&lib, &[trusted], &[], None).unwrap();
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
        let key = signing_key_from_hex(&"cd".repeat(32)).unwrap();
        for bytes in [b"v1 bytes".as_slice(), b"v2 bytes"] {
            std::fs::write(descriptions.join("optimizer.wasm"), bytes).unwrap();
            publish(&descriptions.join("optimizer.toml"), &lib, &key).unwrap();
        }
        assert_eq!(Manifest::load(&lib.join(MANIFEST_FILE)).unwrap().entries().len(), 2, "two versions, two rows");
        let r = verify(&lib, &[key.verifying_key().to_bytes()], &[], Some(&descriptions)).unwrap();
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
        let key = signing_key_from_hex(&"cd".repeat(32)).unwrap();
        for bytes in [b"v1 bytes".as_slice(), b"v2 bytes", b"v1 bytes"] {
            std::fs::write(descriptions.join("optimizer.wasm"), bytes).unwrap();
            publish(&descriptions.join("optimizer.toml"), &lib, &key).unwrap();
        }
        let r = verify(&lib, &[key.verifying_key().to_bytes()], &[], Some(&descriptions)).unwrap();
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
        let key = signing_key_from_hex(&"ab".repeat(32)).unwrap();
        let out = publish(&dir.join("optimizer.toml"), &lib, &key).unwrap();
        let blob = lib.join(out.artifact.to_hex());
        for damage in [b"pretend".as_slice(), b"PRETEND component bytes"] {
            std::fs::write(&blob, damage).unwrap();
            publish(&dir.join("optimizer.toml"), &lib, &key).unwrap();
            assert_eq!(std::fs::read(&blob).unwrap(), b"pretend component bytes", "the damaged blob ({} B) is replaced", damage.len());
        }
        assert!(verify(&lib, &[key.verifying_key().to_bytes()], &[], None).unwrap().problems.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_and_kinds_are_parsed_by_name() {
        assert!(signing_key_from_hex("abc").unwrap_err().contains("64 hex"));
        assert!(signing_key_from_hex(&"zz".repeat(32)).unwrap_err().contains("hex"));
        assert_eq!(publisher_from_str(&format!("ed25519:{}", "01".repeat(32))).unwrap(), [1u8; 32]);
        assert!(publisher_from_str("rsa:00").unwrap_err().contains("ed25519:<64 hex>"));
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
    use ed25519_dalek::SigningKey;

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

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn named(k: &SigningKey) -> String {
        format!("ed25519:{}", hex(&k.verifying_key().to_bytes()))
    }

    /// A unit trusting `trusted`, binding each of `bound` to its patterns, with `reviewers`.
    fn unit(trusted: &[&SigningKey], bound: &[(&SigningKey, &[&str])], reviewers: &[&SigningKey]) -> UnitTrust {
        let list = |ks: &[&SigningKey]| ks.iter().map(|k| format!("\"{}\"", named(k))).collect::<Vec<_>>().join(", ");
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
    fn library(tag: &str, ns: &str, name: &str, publisher: &SigningKey, proposed: bool) -> std::path::PathBuf {
        let dir = scratch(tag);
        std::fs::write(dir.join("c.wasm"), format!("bytes of {ns}/{name}")).unwrap();
        std::fs::write(
            dir.join("c.toml"),
            format!("kind = \"wasm-component\"\nproposed = {proposed}\nbytes = \"c.wasm\"\n[provides]\nns = \"{ns}\"\nname = \"{name}\"\n"),
        )
        .unwrap();
        let lib = dir.join("library");
        publish(&dir.join("c.toml"), &lib, publisher).unwrap();
        lib
    }

    /// The fail-first case of #1081: a line signed by a trusted key the unit binds to other namespaces is `ok` to
    /// `verify` (provenance only) and refused `namespace_not_bound` by a node with the unit. Seen failing first: with
    /// `UnitTrust::line_problems`' binding branch planted out (`if false`), `verify_against_unit` reported no problem.
    #[test]
    fn a_line_its_signer_is_not_bound_to_is_named_namespace_not_bound() {
        let a = key(41);
        let lib = library("not-bound", "route", "optimize", &a, false);
        let r = verify(&lib, &[a.verifying_key().to_bytes()], &[], None).unwrap();
        assert!(r.problems.is_empty(), "provenance alone verifies: {:?}", r.problems);

        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["text"])], &[]), None).unwrap();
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
        let r = verify_against_unit(&lib, &u, None).unwrap();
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
            let r = verify_against_unit(&lib, &u, None).unwrap();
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
        let r = verify_against_unit(&lib, &unit(&[&b], &[(&b, &["route"])], &[]), None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("provenance does not verify"), "{}", r.problems[0]);

        let path = lib.join(MANIFEST_FILE);
        let mut m = Manifest::load(&path).unwrap();
        let mut e = m.entries()[0].clone();
        e.signature = vec![9u8; 64];
        m.upsert(e);
        m.save(&path).unwrap();
        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["text"])], &[]), None).unwrap();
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
        assert!(verify(&lib, &[a.verifying_key().to_bytes()], &[], None).unwrap().problems.is_empty());
        // The signer is bound elsewhere (`text`), so the binding would refuse it too: exactly one problem, the reserved
        // one, pins the order (review round 1, L3).
        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["text"])], &[]), None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("reserved_namespace") && !r.problems[0].contains("namespace_not_bound"), "{}", r.problems[0]);
    }

    /// Review round 1, M1: a line named for the shadow lane — a name or a namespace ending `.shadow` — is refused by every
    /// node at catalogue load (`InstallableCatalog::from_kv`), whatever its bindings, so it is named by from_kv's reason,
    /// not `ok` against a unit that binds it and not `namespace_not_bound` against one that binds it elsewhere. `publish`
    /// accepting such a line is #1128. Seen failing first with the two shadow branches planted out: against the unit
    /// that binds it, `route/optimize.shadow` reported no problem.
    #[test]
    fn a_line_named_for_the_shadow_lane_is_named_by_the_catalogues_reason() {
        let a = key(52);
        for (ns, name, reason) in [("route", "optimize.shadow", "shadow_name"), ("route.shadow", "optimize", "shadow_namespace")] {
            let lib = library("shadow-name", ns, name, &a, false);
            assert!(verify(&lib, &[a.verifying_key().to_bytes()], &[], None).unwrap().problems.is_empty());
            for patterns in [&[ns][..], &["text"][..]] {
                let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, patterns)], &[]), None).unwrap();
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
        accept(&lib, "route/optimize", &reviewer).unwrap();
        assert!(verify(&lib, &[a.verifying_key().to_bytes()], &[], None).unwrap().problems.is_empty());

        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["route"])], &[]), None).unwrap();
        assert_eq!(r.problems.len(), 1, "{:?}", r.problems);
        assert!(r.problems[0].contains("does not promote"), "{}", r.problems[0]);
        let r = verify_against_unit(&lib, &unit(&[&a], &[(&a, &["route"])], &[&reviewer]), None).unwrap();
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
        assert!(verify_against_unit(&lib, &open, None).unwrap().problems.is_empty());

        let dir = scratch("unit-file");
        std::fs::write(dir.join("unit.toml"), "[hosts]\nkinds = [\"blob\"]\naccept_unsigned = true\n").unwrap();
        assert!(UnitTrust::from_unit_file(&dir.join("unit.toml")).unwrap().accept_unsigned());
        assert!(UnitTrust::from_unit_file(&dir.join("absent.toml")).unwrap_err().contains("absent.toml"));
    }
}

#[cfg(test)]
mod d20_tests {
    use super::*;
    use ed25519_dalek::SigningKey;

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
        let publisher = SigningKey::from_bytes(&[21u8; 32]);
        let reviewer = SigningKey::from_bytes(&[22u8; 32]);
        let stranger = SigningKey::from_bytes(&[23u8; 32]);
        let reviewers = [reviewer.verifying_key().to_bytes()];

        let out = publish(&dir.join("opt.toml"), &lib, &publisher).unwrap();
        assert!(out.proposed);
        let listed = list(&lib).unwrap();
        assert!(listed.contains("proposed (shadow lane only until accepted)") && listed.contains("proposed = true"), "{listed}");
        let m = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert!(!m.entries()[0].is_loadable(&reviewers));

        // A stranger's acceptance is a problem verify names; the entry stays unloadable.
        let mut forged = m.clone();
        let e = forged.entries()[0].clone().accepted_by(&stranger).unwrap();
        forged.upsert(e);
        forged.save(&lib.join(MANIFEST_FILE)).unwrap();
        let r = verify(&lib, &[], &reviewers, None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("not a listed reviewer")), "{:?}", r.problems);
        assert!(!Manifest::load(&lib.join(MANIFEST_FILE)).unwrap().entries()[0].is_loadable(&reviewers));
        m.save(&lib.join(MANIFEST_FILE)).unwrap();

        // A forged signature under the reviewer's name.
        let mut forged = m.clone();
        let mut e = forged.entries()[0].clone();
        e.acceptance = Some(crate::catalog::Acceptance { reviewer: reviewer.verifying_key().to_bytes(), signature: [9u8; 64] });
        forged.upsert(e);
        forged.save(&lib.join(MANIFEST_FILE)).unwrap();
        let r = verify(&lib, &[], &[], None).unwrap();
        assert!(r.problems.iter().any(|p| p.contains("does not verify")), "{:?}", r.problems);
        m.save(&lib.join(MANIFEST_FILE)).unwrap();

        // The real acceptance, by ns/name, then by address prefix (already accepted → refused).
        let acc = accept(&lib, "route/optimize", &reviewer).unwrap();
        assert_eq!(acc.reviewer, format!("ed25519:{}", hex(&reviewer.verifying_key().to_bytes())));
        let m2 = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert_eq!(m2.entries().len(), 1, "rewritten in place");
        assert!(m2.entries()[0].is_loadable(&reviewers));
        assert!(m2.entries()[0].verify_provenance(&[publisher.verifying_key().to_bytes()]));
        assert!(verify(&lib, &[publisher.verifying_key().to_bytes()], &reviewers, None).unwrap().problems.is_empty());
        let err = accept(&lib, &out.artifact.to_hex()[..12], &reviewer).unwrap_err();
        assert!(err.contains("already accepted"), "{err}");
        assert!(list(&lib).unwrap().contains("accepted by ed25519:"));
        // ER21 (R19 publish retry): re-running the publish of the same signed content keeps the review — the
        // acceptance is verified again over the new entry and carried. Seen failing first: the row was replaced by an
        // un-accepted one. Changed bytes are a new row that needs its own review.
        publish(&dir.join("opt.toml"), &lib, &publisher).unwrap();
        let m3 = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert_eq!(m3.entries().len(), 1);
        assert!(m3.entries()[0].is_loadable(&reviewers), "a republish of the same content undid the review");
        std::fs::write(dir.join("opt.wasm"), b"other component").unwrap();
        publish(&dir.join("opt.toml"), &lib, &publisher).unwrap();
        let m4 = Manifest::load(&lib.join(MANIFEST_FILE)).unwrap();
        assert!(m4.entries().iter().any(|e| e.acceptance.is_none() && e.artifact != out.artifact), "new bytes, no acceptance");
        std::fs::write(dir.join("opt.wasm"), b"pretend component").unwrap();
        // Selectors refused by name.
        assert!(select_entry(&m2, "abc").unwrap_err().contains("at least 12 hex"));
        assert!(select_entry(&m2, "route/nothing").unwrap_err().contains("no manifest entry"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
