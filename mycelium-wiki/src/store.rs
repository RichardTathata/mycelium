//! The **data-plane interface** — the pluggable backing store a group's wiki lives in. Deliberately
//! substrate-agnostic: an `FsStore` (this crate), a `GitStore`, or — not built — an `S3Store` or a doc-store implement it, and
//! the Mycelium coordination layer (Phase 2) drives whichever the group is configured with.
//!
//! **Concurrency contract.** The store is **airtight under concurrent writers** — it does not *assume*
//! a single writer, it *enforces* one per object via compare-and-swap. Two writers (e.g. a transient
//! split-brain where the ring briefly elects two curators) can no longer clobber each other:
//!
//! - **Section body edits** go through [`write_section`](WikiStore::write_section), a CAS keyed on the
//!   section's own version — an independent slot per section, so two curators editing *different*
//!   sections of one page never contend, and two editing the *same* section serialise (the stale one
//!   gets [`WikiError::Conflict`] and must re-read + re-reconcile).
//! - **Membership / order / page attributes** go through [`update_manifest`](WikiStore::update_manifest),
//!   a CAS keyed on the manifest version.
//! - A CAS write returns [`WikiError::Conflict`] instead of silently overwriting; the curator treats
//!   that as "re-read the committed state and re-apply".
//!
//! The CAS is **at-least-once, never-lose**: a version can be consumed by a follower (who reads it and
//! builds the next version on top) and then re-applied on the original writer's retry, so a `Conflict`
//! caller may apply its edit more than once — but no committed edit is ever *lost*. Exactly-once
//! *effect* therefore comes from the caller's reconcile being **idempotent** (the append-merge skips an
//! already-contained edit) — the same at-least-once + idempotent-merge = exactly-once-effect contract
//! the tuple space and blackboard use (see `docs/design/exactly-once-effect.md`). Bounded disk (old
//! versions are GC'd) is why the store cannot promise exactly-once at its own layer.
//!
//! Readers never see a torn *object*: a store publishes each object atomically. They can see a
//! half-applied *multi-section* edit: a [`read`](WikiStore::read) joins the manifest with each section
//! at its newest committed version, so on a store whose manifest names ids, not versions (`FsStore`), a
//! page read is not a snapshot across sections (decision D6; a revision-consistent read is not built).
//! `GitStore` reads one commit: atomic for a [`write_page`](WikiStore::write_page) or a
//! [`write_pages`](WikiStore::write_pages) batch, but the CAS pair is a commit per section, so a
//! multi-section edit through it is half-visible there as well.
//! [`write_page`](WikiStore::write_page) remains as a non-CAS full-replace convenience (page bootstrap /
//! tests); the concurrent write path is the CAS pair.

use std::collections::BTreeMap;

use crate::model::{Page, Predicate, Section, SectionId, SectionRef, WikiError};

/// One whole page in a [`write_pages`](WikiStore::write_pages) batch (council-substrate P6.1).
#[derive(Debug, Clone)]
pub struct PageWrite {
    pub path:       String,
    pub attributes: BTreeMap<String, String>,
    pub sections:   Vec<Section>,
}

/// A page read together with the compare-and-swap version tokens a curator needs to write it back
/// safely. The curator reads this, reconciles, then writes each section (and, on a membership change,
/// the manifest) against the versions it saw — a mismatch means someone else committed in between.
pub struct VersionedPage {
    /// The manifest's section render order (membership + sequence), as committed.
    pub order: Vec<SectionId>,
    /// Page-level attributes, as committed.
    pub attributes: BTreeMap<String, String>,
    /// The manifest's current version — the CAS token for [`update_manifest`](WikiStore::update_manifest).
    pub manifest_version: u64,
    /// **Every** section that has an object on the store — `id -> (version, content)` — including
    /// sections not (yet) referenced by `order` (an in-flight membership add). The `version` is the CAS
    /// token for [`write_section`](WikiStore::write_section); the content is the reconcile base.
    pub sections: BTreeMap<SectionId, (u64, Section)>,
}

/// A group's wiki backing store. All methods are `&self` — a store handle is shared; a curator holds
/// the write side, readers hold read handles to the same underlying store.
pub trait WikiStore: Send + Sync {
    /// A stable locator for this store (a path / bucket-prefix / URI) — what the curator advertises so
    /// group agents can reach it directly for reads.
    fn location(&self) -> String;

    /// Read a page: its manifest joined with the live section bodies it references, in render order.
    /// `None` if the page has no manifest. Sections present on the store but **not** referenced by the
    /// manifest are invisible here, so a section being added is not seen before its manifest commits.
    /// Each referenced section is read at its **newest committed version**: this is not a snapshot of
    /// one revision across sections (D6), and a multi-section edit in progress can be seen half-applied.
    fn read(&self, page: &str) -> Result<Option<Page>, WikiError>;

    /// The **curator's** richer read: the page plus the CAS version tokens for its manifest and each
    /// section (including in-flight orphans). `None` if the page has no manifest. Used to drive
    /// [`write_section`] / [`update_manifest`].
    ///
    /// [`write_section`]: WikiStore::write_section
    /// [`update_manifest`]: WikiStore::update_manifest
    fn read_versioned(&self, page: &str) -> Result<Option<VersionedPage>, WikiError>;

    /// Find sections matching `predicate` across all pages (structured attribute filter — the
    /// scope/id query, not similarity search). Only manifest-referenced sections are considered.
    fn query(&self, predicate: &Predicate) -> Result<Vec<SectionRef>, WikiError>;

    /// **Compare-and-swap write of one section body** (the concurrent write path). `expected` is the
    /// section's current version as read via [`read_versioned`](WikiStore::read_versioned) — `None`
    /// means "this section must not yet exist" (a create). Returns the new version on success, or
    /// [`WikiError::Conflict`] if the on-store version has moved since `expected` (the caller re-reads
    /// and retries). Does **not** touch the manifest — membership is a separate CAS.
    fn write_section(
        &self, page: &str, section: &Section, expected: Option<u64>,
    ) -> Result<u64, WikiError>;

    /// **Compare-and-swap update of a page's manifest** — its section `order` and page `attributes`.
    /// Used only when section *membership*/order or page attributes change, not for body edits.
    /// `expected` is the current manifest version (`None` = the page must not yet exist). Returns the
    /// new manifest version, or [`WikiError::Conflict`] if it moved since `expected`.
    fn update_manifest(
        &self, page: &str, order: &[SectionId], attributes: &BTreeMap<String, String>,
        expected: Option<u64>,
    ) -> Result<u64, WikiError>;

    /// **Non-CAS full-replace convenience** (page bootstrap, tests, one-shot imports): replace a page
    /// with `sections` + page `attributes`, dropping sections no longer referenced. Force-writes over
    /// whatever is there; it does **not** guard against a concurrent writer, so it is *not* the curator
    /// path — use [`write_section`](WikiStore::write_section) + [`update_manifest`](WikiStore::update_manifest)
    /// there. Each object is published atomically, sections first and the manifest last; a replaced
    /// section is visible as soon as it lands, so a reader can see the page half-replaced (D6).
    fn write_page(
        &self, page: &str, sections: &[Section], attributes: &BTreeMap<String, String>,
    ) -> Result<(), WikiError>;

    /// List the paths of all pages that currently have a manifest.
    fn list_pages(&self) -> Result<Vec<String>, WikiError>;

    /// **Batch write of whole pages** (council-substrate P6.1), applied in slice order. `label` is
    /// provenance for stores that record it (a commit message fragment); others ignore it.
    ///
    /// The default is the plain per-page loop — `FsStore` semantics unchanged (and any store's that keeps
    /// the default), and an
    /// error may leave a prefix applied, and the page it stopped in partly replaced: its sections written
    /// so far are read at their new versions under the old manifest (D6). A retry re-applies
    /// idempotently; on `FsStore` an object already holding the content is not republished. A store with a cheaper or atomic batch primitive overrides it:
    /// `GitStore` lands the whole batch as **one commit** (the deployment's per-meeting boundary
    /// commit), runs its write gate **once over the full batch**, and makes a gate refusal
    /// **whole-batch atomic** — nothing commits, so the repository only ever holds whole batches.
    fn write_pages(&self, pages: &[PageWrite], label: &str) -> Result<(), WikiError> {
        let _ = label;
        for p in pages {
            self.write_page(&p.path, &p.sections, &p.attributes)?;
        }
        Ok(())
    }

    /// **Remove a page from the store** — the right-to-erasure verb (GDPR Art. 17 / the
    /// `docs/audit/export-retention-erasure.md` procedure). Removes the page's manifest and every section
    /// object so no read or query path can serve it; sub-pages nested under the path are **not**
    /// touched. Returns `Ok(true)` if the page existed, `Ok(false)` if there was nothing to remove
    /// (idempotent — a retry after a partial failure completes the erasure). `label` is provenance
    /// for stores that record it.
    ///
    /// What "removed" means is the store's honest ceiling, and differs by store:
    /// `FsStore` deletes the objects — the bytes are gone (modulo filesystem forensics — full
    /// erasure of a corpus additionally follows the crypto-shred procedure). `GitStore` commits a
    /// removal **at tip**: the page stops being served, but git *history retains it by design* —
    /// that is redaction, not erasure, which is exactly why the git-as-truth envelope (E1) is
    /// limited to public-record corpora. An erasable corpus belongs on an erasable store with
    /// the `GitMirror` projection sink (erase here, then rebuild the mirror per its documented
    /// erasure procedure — the sink is feature-gated behind `git-mirror`).
    ///
    /// The default **fails closed** (`Err`, "not implemented"): a store that has not implemented
    /// erasure must never silently pretend it erased.
    fn remove_page(&self, page: &str, label: &str) -> Result<bool, WikiError> {
        let _ = (page, label);
        Err(WikiError::Io(std::io::Error::other(
            "this WikiStore does not implement remove_page (right-to-erasure)",
        )))
    }

    /// **Bring this store's local view up to date with its shared backing** (council-substrate
    /// P6.3). Default: no-op — a store on shared backing (`FsStore` on a shared mount; an object store,
    /// were one built) is inherently shared, so a promoted curator
    /// already sees the truth. A store with node-local state (`GitStore`: a per-node clone)
    /// overrides it (fetch + adopt the remote head). The curator calls this **at promotion, before
    /// serving** — and refuses the curatorship on failure, because a knowingly-stale curator is
    /// the data-loss path.
    fn refresh(&self) -> Result<(), WikiError> {
        Ok(())
    }

    /// **Would a write of `page` (and of `section`, if given) be refused for its name?** The cheap, syntactic half
    /// of the store's write checks, so a front door can answer a proposal the store will refuse at once instead of
    /// queueing it (ER41 review round 1: the route answered 200 and the curator dropped the proposal later). Checks
    /// that read the store (`FsStore`'s case check, `GitStore`'s directory check) stay at the write. Default: accepts.
    fn check_write_path(&self, page: &str, section: Option<&str>) -> Result<(), WikiError> {
        let _ = (page, section);
        Ok(())
    }

    /// **Make this store's local writes visible to other nodes' views** (P6.3). Default: no-op —
    /// inherently-shared stores have nothing to publish. `GitStore` pushes to its remote (with a
    /// plumbing merge retry and a post-push divergence tripwire). The curator calls this
    /// best-effort after each applied round — a publish failure is logged, never fails the apply
    /// (the writes are committed locally; the next round retries).
    fn publish(&self) -> Result<(), WikiError> {
        Ok(())
    }
}

/// **Authority at execution** (Boundary H item A1, `docs/design/authority-at-execution.md`).
///
/// The fence above answers one question inside the git transaction: *is the appointment ref still
/// the one this writer was configured with?* It cannot answer the time questions, because git has
/// no clock it trusts: *has the mandate's window closed? Has it been revoked? Does this writer even
/// know, or has it heard nothing from the authority for too long?*
///
/// A `WriteAuthority` answers those. `GitStore` asks it **on every commit
/// attempt, immediately before the ref transaction**, and **before every push attempt**. So a
/// queued round applied an hour after it was proposed, a compare-and-swap retry, and a publish of
/// commits made while the writer was still authorised are each checked afresh. Authority is
/// re-established at the point of the write, never inherited from when the work was accepted.
///
/// The two checks compose rather than overlap: this one is made just before the transaction, and
/// the fence's `verify` holds through it. Neither alone is the whole contract.
///
/// [`FsStore`](crate::FsStore) asks it too, before each of its mutations, once one is attached with
/// [`FsStore::with_authority`](crate::FsStore::with_authority) (closure plan C6). It has no
/// appointment fence, so for it this is the whole check: the window, the epoch and revocation.
///
/// This crate's data plane has no Mycelium dependency, so the trait is the seam. The Mycelium
/// implementation, over `mycelium::mandate::authority::ExecutionGate`, is
/// `mycelium_wiki::ExecutionGateAuthority` (feature `execution-authority`).
pub trait WriteAuthority: Send + Sync {
    /// May a write proceed **now**? `Err` carries a human-readable reason, surfaced as
    /// [`WikiError::authority_refused`](crate::WikiError::authority_refused).
    fn authorize_write(&self) -> Result<(), String>;
}
