//! `FsStore` — the filesystem-directory reference implementation of [`WikiStore`]. Trivial,
//! dependency-light, Docker-free, CI-testable; the shape an on-site datacentre's shared directory (or,
//! were an `S3Store` built, a bucket) takes. Layout, per group:
//!
//! ```text
//! {root}/{group}/pages/{page-path}/manifest.v{N}.json     (Manifest, version N)
//! {root}/{group}/pages/{page-path}/sec/{section}.v{N}.json (Section, version N)
//! ```
//!
//! **Objects are versioned in the filename and immutable once published.** A write publishes a *new*
//! version with [`std::fs::hard_link`], which is atomic and **fails if that version already exists** —
//! so it is a true compare-and-swap: two writers racing for the same next version, exactly one wins and
//! the other gets [`WikiError::Conflict`]. There are no in-place overwrites and no lock files (so no
//! stale-lock deadlock on a writer crash — a crashed writer leaves at worst an ignored temp file). The
//! highest version present is authoritative; older versions are GC'd once a newer one commits. A reader
//! always reads a *complete* object (the content is fully written before the atomic link publishes it).
//!
//! **A page read is not a snapshot across sections** (decision D6 of the engineering review of
//! 2026-11-26). The manifest names section ids, not versions, so a read returns each section at its
//! newest committed version: a section replaced by a write still in progress (or interrupted) is
//! visible before the manifest is written, and a page can join sections from different revisions.
//! Entering via the manifest hides only sections no manifest names yet — a new section of an
//! in-flight membership add. A revision-consistent read would need the manifest to pin versions, an
//! on-disk format change; it is not built (`docs/features/wiki-substrate.md`). `GitStore` reads one
//! commit and is atomic per commit — a whole page for `write_page`, a batch for `write_pages` — but a
//! curator's multi-section edit is one `write_section` commit per section, so it is half-visible there too.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::de::DeserializeOwned;

use crate::model::{Manifest, Page, Predicate, Section, SectionId, SectionRef, WikiError};
use crate::store::{VersionedPage, WikiStore};

/// A filesystem-backed group wiki rooted at `{root}/{group}`.
pub struct FsStore {
    group_root: PathBuf,
    tmp_seq:    AtomicU64,
    /// Serializes this process's mutators (leaf; never nested). Per-object CAS
    /// already resolves write-write races, but `remove_page` deletes *many*
    /// objects and must not interleave with a write recreating the page
    /// mid-erasure (a manifest published between the manifest deletions and the
    /// `sec/` sweep would survive pointing at deleted sections). In-process
    /// only — the curator hosts apply/ingest/erase on one process; across
    /// processes the CAS versioning remains the (weaker) backstop, and erasure
    /// stays idempotent so a torn cross-process race is repaired by retrying.
    mutate:     Mutex<()>,
    /// Optional authority at execution (closure plan C6), asked before each mutation.
    authority:  Option<std::sync::Arc<dyn crate::store::WriteAuthority>>,
    /// Writes refused because their path differs only in ASCII case from one in use (see `page_dir_for_write`).
    case_refusals: AtomicU64,
}

/// Parse a versioned object filename `{base}.v{N}.json` → `(base, N)`. `None` if it doesn't match
/// (a stray non-versioned file, a temp file, an id with no version suffix). `base` may itself contain
/// dots — the version is taken from the *last* `.v<digits>` before `.json`.
/// The directory of a page's section objects, inside the page's directory.
const SEC: &str = "sec";
/// The base name of a page's manifest objects.
const MANIFEST: &str = "manifest";

fn parse_versioned(fname: &str) -> Option<(&str, u64)> {
    let stem = fname.strip_suffix(".json")?;
    let vpos = stem.rfind(".v")?;
    let (base, vpart) = stem.split_at(vpos);
    let digits = &vpart[2..];
    if base.is_empty() || digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((base, digits.parse().ok()?))
}

impl FsStore {
    /// Open (creating if absent) the store for `group` under `root`. The group's pages live under
    /// `{root}/{group}/pages/`.
    pub fn open(root: impl AsRef<Path>, group: &str) -> Result<Self, WikiError> {
        let group_root = root.as_ref().join(group);
        fs::create_dir_all(group_root.join("pages"))?;
        Ok(Self {
            group_root, tmp_seq: AtomicU64::new(0), mutate: Mutex::new(()), authority: None,
            case_refusals: AtomicU64::new(0),
        })
    }

    /// **Authority at execution** (Boundary H closure plan C6): ask `authority` before every
    /// mutation (`write_section`, `update_manifest`, `write_page`, `remove_page`), after this
    /// store's own mutation lock is taken and before anything is written. A refusal writes nothing
    /// and returns [`WikiError::authority_refused`]. The same seam as `GitStore`'s; there is no
    /// appointment fence here, so the authority is the whole check.
    pub fn with_authority(mut self, authority: std::sync::Arc<dyn crate::store::WriteAuthority>) -> Self {
        self.authority = Some(authority);
        self
    }

    /// Writes refused because their page path differs only in ASCII case from a page or directory already in the
    /// store (`Notes` beside `notes`): on a case-insensitive filesystem the two are one directory, and the second write
    /// replaced the first.
    pub fn case_refusals(&self) -> u64 { self.case_refusals.load(Ordering::Relaxed) }

    fn authorize(&self) -> Result<(), WikiError> {
        match &self.authority {
            Some(a) => a.authorize_write().map_err(WikiError::authority_refused),
            None => Ok(()),
        }
    }

    fn pages_root(&self) -> PathBuf { self.group_root.join("pages") }

    /// Resolve a page path safely under `pages/` — reject `..`, absolute, or empty components.
    fn page_dir(&self, page: &str) -> Result<PathBuf, WikiError> {
        let mut dir = self.pages_root();
        for comp in page.split('/') {
            if comp.is_empty() || comp == "." || comp == ".." || comp.contains('\\') {
                return Err(WikiError::BadPath(page.to_string()));
            }
            dir.push(comp);
        }
        Ok(dir)
    }

    /// [`page_dir`](Self::page_dir) for a **write** (ER41): also refuse a component the store's own layout uses —
    /// `sec`, the directory of a page's section objects, and a name shaped like a stored object
    /// (`manifest.v1.json`), which would make its parent read as a page whose manifest is a directory. Before, a
    /// page under `a/sec/` was missing from list and query, erasing `a` erased it, and rewriting `x` collected page
    /// `x/sec`'s manifest as an orphan section. Reads and [`remove_page`](WikiStore::remove_page) still take such a
    /// path, so a page an older store wrote there stays readable and erasable.
    fn page_dir_for_write(&self, page: &str) -> Result<PathBuf, WikiError> {
        let dir = self.page_dir_syntax_for_write(page)?;
        // A component that differs only in ASCII case from an entry already beside it is refused, on every filesystem:
        // on a case-insensitive one (macOS's default) it is that entry, and `Notes` then `notes` replaced the first page
        // (found by the ER41 review). Unicode case and normalisation are not checked.
        let mut parent = self.pages_root();
        for comp in page.split('/') {
            let rd = match fs::read_dir(&parent) {
                Ok(rd) => rd,
                Err(e) if e.kind() == ErrorKind::NotFound => break, // nothing deeper exists yet
                Err(e) => return Err(e.into()),
            };
            // An entry of exactly this name is this component: accepted, whatever case variants sit beside it (review
            // round 3 — on a case-sensitive filesystem `Notes` and `notes` can both exist from before the refusal, and
            // refusing froze both). Only a case variant of a *different* entry is refused; on a case-insensitive
            // filesystem the two cannot coexist, so the protection there is unchanged.
            let mut variant: Option<String> = None;
            let mut exact = false;
            for entry in rd {
                let name = entry?.file_name();
                let name = name.to_string_lossy();
                if name == comp {
                    exact = true;
                    break;
                }
                if variant.is_none() && name.eq_ignore_ascii_case(comp) {
                    variant = Some(name.into_owned());
                }
            }
            if let (false, Some(name)) = (exact, variant) {
                self.case_refusals.fetch_add(1, Ordering::Relaxed);
                return Err(WikiError::BadPath(format!("{page} (differs only in case from {name:?})")));
            }
            parent.push(comp);
        }
        Ok(dir)
    }

    /// The syntactic half of [`page_dir_for_write`](Self::page_dir_for_write): reads nothing.
    fn page_dir_syntax_for_write(&self, page: &str) -> Result<PathBuf, WikiError> {
        // In any case (review round 1): on a case-insensitive filesystem `x/SEC` is the directory `x/sec`.
        if page.split('/').any(|c| c.eq_ignore_ascii_case(SEC) || parse_versioned(&c.to_ascii_lowercase()).is_some()) {
            return Err(WikiError::BadPath(page.to_string()));
        }
        self.page_dir(page)
    }

    /// A section id the store can hold (ER41): `manifest` is refused — in a section directory a `manifest` object is
    /// the manifest of a page an older store nested there, never a section.
    ///
    /// And an id is one path component (found while building ER41): not empty, `.` or `..`, and no `/` or `\` —
    /// the id is joined into a file name, and `../manifest` linked a file outside the page before the head check rolled
    /// it back.
    fn check_section_id(id: &str) -> Result<(), WikiError> {
        if id.eq_ignore_ascii_case(MANIFEST) || id.is_empty() || id == "." || id == ".." || id.contains('/') || id.contains('\\') {
            return Err(WikiError::BadPath(format!("section id {id:?}")));
        }
        Ok(())
    }

    fn sec_dir(page_dir: &Path) -> PathBuf { page_dir.join(SEC) }

    fn tmp_name(&self) -> String {
        format!(".tmp.{}.{}", std::process::id(), self.tmp_seq.fetch_add(1, Ordering::Relaxed))
    }

    /// The highest committed version of object `base` in `dir`, with its path. `None` if `dir` is
    /// absent or holds no version of `base`.
    fn highest(&self, dir: &Path, base: &str) -> Result<Option<(u64, PathBuf)>, WikiError> {
        let rd = match fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut best: Option<(u64, PathBuf)> = None;
        for entry in rd {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue; // a directory is a nested page, never an object
            }
            let name = entry.file_name();
            if let Some((b, n)) = parse_versioned(&name.to_string_lossy())
                && b == base
                && best.as_ref().is_none_or(|(bn, _)| n > *bn)
            {
                best = Some((n, entry.path()));
            }
        }
        Ok(best)
    }

    /// Read the highest committed version of object `base` in `dir` and deserialise it, returning
    /// `(version, value)`. Robust to a concurrent GC removing the head between the directory scan and
    /// the open (re-scans); `None` if no version exists.
    fn read_object<T: DeserializeOwned>(&self, dir: &Path, base: &str) -> Result<Option<(u64, T)>, WikiError> {
        for _ in 0..8 {
            let Some((n, path)) = self.highest(dir, base)? else { return Ok(None) };
            match fs::read(&path) {
                Ok(bytes) => return Ok(Some((n, serde_json::from_slice(&bytes)?))),
                Err(e) if e.kind() == ErrorKind::NotFound => continue, // GC raced the head away; re-scan
                Err(e) => return Err(e.into()),
            }
        }
        Ok(None) // repeatedly lost to GC (astronomically unlikely) — treat as absent
    }

    /// Every distinct section id that has an object in `sec_dir` (including in-flight orphans not yet
    /// in a manifest). Not `manifest`: in a section directory that is a nested page's manifest (ER41).
    fn section_ids(sec_dir: &Path) -> Result<Vec<String>, WikiError> {
        let mut ids = BTreeSet::new();
        match fs::read_dir(sec_dir) {
            Ok(rd) => for entry in rd {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                if let Some((base, _)) = parse_versioned(&entry.file_name().to_string_lossy())
                    && base != MANIFEST
                {
                    ids.insert(base.to_string());
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(ids.into_iter().collect())
    }

    /// Publish `bytes` as version `target` of `base` in `dir`, atomically via hard-link. `Ok(true)` if
    /// this call created it; `Ok(false)` if that version already existed (a concurrent writer won the
    /// slot). The content is fully written to a temp file first, so the published object is never torn.
    fn cas_publish(&self, dir: &Path, base: &str, target: u64, bytes: &[u8]) -> Result<bool, WikiError> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join(self.tmp_name());
        fs::write(&tmp, bytes)?;
        let dst = dir.join(format!("{base}.v{target}.json"));
        let created = match fs::hard_link(&tmp, &dst) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => false,
            Err(e) => { let _ = fs::remove_file(&tmp); return Err(e.into()); }
        };
        let _ = fs::remove_file(&tmp); // drop the temp name; the hard-linked object keeps the content
        Ok(created)
    }

    /// Compare-and-swap write: publish `bytes` as the successor of version `expected` (`None` ⇒ the
    /// first version). Returns the new version, or [`WikiError::Conflict`] if the slot was taken or the
    /// write did not become the head (a stale writer filling a GC gap below the real head — that must
    /// not count as a commit, or its content would be silently shadowed).
    fn write_object_cas(&self, dir: &Path, base: &str, expected: Option<u64>, bytes: &[u8]) -> Result<u64, WikiError> {
        let target = expected.unwrap_or(0) + 1;
        if !self.cas_publish(dir, base, target, bytes)? {
            return Err(WikiError::Conflict);
        }
        // Confirm we are the new head. If someone else is already higher, our version is either a
        // superseded intermediate or a gap-fill below the head; in both cases the safe move is to roll
        // back and report Conflict so the caller re-reads and re-reconciles against the true head.
        let head = self.highest(dir, base)?.map_or(0, |(n, _)| n);
        if head != target {
            let _ = fs::remove_file(dir.join(format!("{base}.v{target}.json")));
            return Err(WikiError::Conflict);
        }
        self.gc_below(dir, base, target); // bound disk to the live version (best effort)
        Ok(target)
    }

    /// Best-effort non-CAS write: publish `bytes` as head, retrying past any concurrent advance. For
    /// the single-writer convenience paths ([`write_page`](WikiStore::write_page)); not the curator.
    /// **A head that already holds `bytes` is left as it is** and its version returned: an unchanged
    /// rewrite records nothing, as `GitStore`'s does and as `write_pages` promises (ER30, R6-09 — before
    /// it every rewrite published head+1, moving every CAS token a curator held). **Unguarded, as
    /// `write_page` is:** if another process publishes different bytes between the comparison and the
    /// return, its write is the head and this call's identical content is not republished over it.
    fn force_write(&self, dir: &Path, base: &str, bytes: &[u8]) -> Result<u64, WikiError> {
        for _ in 0..32 {
            let head = self.highest(dir, base)?;
            if let Some((n, path)) = &head {
                match fs::read(path) {
                    Ok(current) if current == bytes => return Ok(*n),
                    Ok(_) => {}
                    Err(e) if e.kind() == ErrorKind::NotFound => continue, // GC raced the head away; re-scan
                    Err(e) => return Err(e.into()),
                }
            }
            let cur = head.map(|(n, _)| n);
            match self.write_object_cas(dir, base, cur, bytes) {
                Err(WikiError::Conflict) => continue,
                other => return other,
            }
        }
        Err(WikiError::Conflict)
    }

    /// Remove every version of `base` in `dir` below `keep_from` (best effort).
    fn gc_below(&self, dir: &Path, base: &str, keep_from: u64) {
        if let Ok(rd) = fs::read_dir(dir) {
            for entry in rd.flatten() {
                if let Some((b, n)) = parse_versioned(&entry.file_name().to_string_lossy())
                    && b == base && n < keep_from
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }

    /// Remove every version of `base` in `dir` (best effort) — used to drop a section a page edit no
    /// longer references.
    fn gc_all(&self, dir: &Path, base: &str) { self.gc_below(dir, base, u64::MAX); }

    /// Recursively collect `(page-path, page-dir)` for every dir under `pages/` that has a manifest.
    fn walk_pages(&self) -> Result<Vec<(String, PathBuf)>, WikiError> {
        let root = self.pages_root();
        let mut out = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if self.highest(&dir, "manifest")?.is_some()
                && let Ok(rel) = dir.strip_prefix(&root)
            {
                out.push((rel.to_string_lossy().replace('\\', "/"), dir.clone()));
            }
            for entry in fs::read_dir(&dir)? {
                let p = entry?.path();
                // Every directory, `sec/` included: a page's `sec/` holds only its section objects (files), and a
                // directory inside one is a page an older store accepted under that name (ER41).
                if p.is_dir() {
                    stack.push(p);
                }
            }
        }
        Ok(out)
    }
}

impl WikiStore for FsStore {
    fn check_write_path(&self, page: &str, section: Option<&str>) -> Result<(), WikiError> {
        self.page_dir_syntax_for_write(page)?;
        section.map_or(Ok(()), Self::check_section_id)
    }

    fn location(&self) -> String {
        self.group_root.to_string_lossy().into_owned()
    }

    fn read(&self, page: &str) -> Result<Option<Page>, WikiError> {
        let dir = self.page_dir(page)?;
        let Some((_mv, manifest)) = self.read_object::<Manifest>(&dir, "manifest")? else { return Ok(None) };
        let sec_dir = Self::sec_dir(&dir);
        let mut sections = Vec::with_capacity(manifest.order.len());
        for id in &manifest.order {
            // A manifest id whose section object is missing (mid-write / GC) is skipped, not an error.
            if let Some((_v, sec)) = self.read_object::<Section>(&sec_dir, id)? {
                sections.push(sec);
            }
        }
        Ok(Some(Page { path: page.to_string(), attributes: manifest.attributes, sections }))
    }

    fn read_versioned(&self, page: &str) -> Result<Option<VersionedPage>, WikiError> {
        let dir = self.page_dir(page)?;
        let Some((manifest_version, manifest)) = self.read_object::<Manifest>(&dir, "manifest")? else {
            return Ok(None);
        };
        let sec_dir = Self::sec_dir(&dir);
        let mut sections = BTreeMap::new();
        for id in Self::section_ids(&sec_dir)? {
            if let Some((v, sec)) = self.read_object::<Section>(&sec_dir, &id)? {
                sections.insert(sec.id.clone(), (v, sec));
            }
        }
        Ok(Some(VersionedPage {
            order: manifest.order, attributes: manifest.attributes, manifest_version, sections,
        }))
    }

    fn query(&self, predicate: &Predicate) -> Result<Vec<SectionRef>, WikiError> {
        let mut hits = Vec::new();
        for (page, dir) in self.walk_pages()? {
            let Some((_mv, manifest)) = self.read_object::<Manifest>(&dir, "manifest")? else { continue };
            let sec_dir = Self::sec_dir(&dir);
            for id in &manifest.order {
                if let Some((_v, sec)) = self.read_object::<Section>(&sec_dir, id)?
                    && predicate.matches(&sec.attributes)
                {
                    hits.push(SectionRef {
                        page: page.clone(), id: sec.id, heading: sec.heading, attributes: sec.attributes,
                    });
                }
            }
        }
        Ok(hits)
    }

    fn write_section(&self, page: &str, section: &Section, expected: Option<u64>) -> Result<u64, WikiError> {
        let _guard = self.mutate.lock().unwrap_or_else(|e| e.into_inner());
        self.authorize()?;
        Self::check_section_id(&section.id)?;
        let sec_dir = Self::sec_dir(&self.page_dir_for_write(page)?);
        self.write_object_cas(&sec_dir, &section.id, expected, &serde_json::to_vec_pretty(section)?)
    }

    fn update_manifest(
        &self, page: &str, order: &[SectionId], attributes: &BTreeMap<String, String>, expected: Option<u64>,
    ) -> Result<u64, WikiError> {
        let _guard = self.mutate.lock().unwrap_or_else(|e| e.into_inner());
        self.authorize()?;
        let dir = self.page_dir_for_write(page)?;
        // Only ids new to the manifest: one an older store accepted is the page's own (review round 1 — refusing it
        // left the curator's section write orphaned, and the page unreachable by any edit).
        let current: BTreeSet<SectionId> = self.read_object::<Manifest>(&dir, MANIFEST).ok().flatten()
            .map(|(_, m)| m.order.into_iter().collect()).unwrap_or_default();
        for id in order.iter().filter(|id| !current.contains(*id)) {
            Self::check_section_id(id)?;
        }
        let manifest = Manifest { order: order.to_vec(), attributes: attributes.clone() };
        self.write_object_cas(&dir, "manifest", expected, &serde_json::to_vec_pretty(&manifest)?)
    }

    fn write_page(
        &self, page: &str, sections: &[Section], attributes: &BTreeMap<String, String>,
    ) -> Result<(), WikiError> {
        let _guard = self.mutate.lock().unwrap_or_else(|e| e.into_inner());
        self.authorize()?;
        let dir = self.page_dir_for_write(page)?;
        for sec in sections {
            Self::check_section_id(&sec.id)?;
        }
        let sec_dir = Self::sec_dir(&dir);
        // 1. Section objects first (each force-published) — so the manifest's referents all exist.
        for sec in sections {
            self.force_write(&sec_dir, &sec.id, &serde_json::to_vec_pretty(sec)?)?;
        }
        // 2. Manifest LAST — the commit point a reader enters through.
        let manifest = Manifest {
            order: sections.iter().map(|s| s.id.clone()).collect(),
            attributes: attributes.clone(),
        };
        self.force_write(&dir, "manifest", &serde_json::to_vec_pretty(&manifest)?)?;
        // 3. GC section objects this edit no longer references (best effort).
        let keep: BTreeSet<&str> = sections.iter().map(|s| &*s.id).collect();
        if let Ok(ids) = Self::section_ids(&sec_dir) {
            for id in ids {
                if !keep.contains(id.as_str()) { self.gc_all(&sec_dir, &id); }
            }
        }
        Ok(())
    }

    fn list_pages(&self) -> Result<Vec<String>, WikiError> {
        let mut pages: Vec<String> = self.walk_pages()?.into_iter().map(|(p, _)| p).collect();
        pages.sort();
        Ok(pages)
    }

    fn remove_page(&self, page: &str, label: &str) -> Result<bool, WikiError> {
        let _ = label; // the filesystem records no provenance; the caller's audit trail does
        let _guard = self.mutate.lock().unwrap_or_else(|e| e.into_inner());
        self.authorize()?;
        let dir = self.page_dir(page)?;
        let existed = self.highest(&dir, MANIFEST)?.is_some();
        // A section an older store let a page name `manifest` is this page's to erase; otherwise a `manifest` object
        // in `sec/` is a page nested there (ER41), not this page's.
        let own_manifest_section = self.read_object::<Manifest>(&dir, MANIFEST).ok().flatten()
            .is_some_and(|(_, m)| m.order.iter().any(|id| &**id == MANIFEST));
        // Erasure is strict, unlike GC: every deletion error propagates so the caller knows the
        // erasure is incomplete (and retries — the verb is idempotent). Order matters for readers:
        // the manifest files go first (readers enter via the manifest, so the page disappears
        // before its bodies do), then the section objects in `sec/`. Sub-pages are *directories* —
        // beside `sec/`, or (written by an older store) inside it — and are deliberately left standing.
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        for entry in rd {
            let entry = entry?;
            // Regular files directly in the page dir are manifest versions + their temp files.
            if entry.file_type()?.is_file() {
                fs::remove_file(entry.path())?;
            }
        }
        let sec_dir = Self::sec_dir(&dir);
        match fs::read_dir(&sec_dir) {
            Ok(rd) => for entry in rd {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue; // a page nested in `sec/` (ER41)
                }
                let nested_manifest = parse_versioned(&entry.file_name().to_string_lossy())
                    .is_some_and(|(base, _)| base == MANIFEST);
                if nested_manifest && !own_manifest_section {
                    continue;
                }
                fs::remove_file(entry.path())?;
            },
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let _ = fs::remove_dir(&sec_dir); // best-effort: succeeds only when nothing is nested in it
        let _ = fs::remove_dir(&dir); // best-effort: succeeds only when no sub-pages remain
        Ok(existed)
    }
}

#[cfg(test)]
mod tests;
