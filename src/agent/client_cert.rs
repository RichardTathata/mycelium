//! Client certificates for services (identity-and-lifecycle I1, D1) — the fold that says which of a client
//! principal's keys is **current**.
//!
//! ## What a client certificate is
//!
//! A certificate the fleet CA issues to a service's process (`mycelium tls issue --client <name> --issuer
//! <issuer>`), naming `mycelium-client://{issuer}/{name}` and nothing else, for the gateway principal
//! `token:{issuer}/{name}` (`mycelium_core::tls::client_identity`). Both mesh verifiers refuse it, so a
//! client key never joins the transport; `NodeTls::verify_member_cert`, the chain alone, still accepts it,
//! and this fold uses that to judge its issuance.
//!
//! ## Records
//!
//! `sys/client-cert/{principal-hex}/{key-hex}` = the certificate's DER, published by
//! `POST /gateway/identity/client-cert`. The namespace is not self-owned (absent from
//! `SELF_OWNED_SYS_PREFIXES`, so the `sys/` tripwire never counts a write to it) and any member's own
//! `kv().set` can write it — the raw KV route's `sys/` refusal binds gateway clients, not members. So a
//! record is judged by **the certificate it holds**, never by its KV write time: the fleet CA issued it,
//! it names exactly the principal and the key its path names, and its issuance (the serial, in ms) is no
//! later than the wall clock plus the skew bound. A record that fails any of these is ignored.
//!
//! ## Supersession, not revocation
//!
//! A client has no entry in the revocation ledger (`sys/revocation/{node}/` is node-keyed). A client key
//! is retired by **issuing the principal a newer certificate**. Per principal this fold keeps a
//! **high-water mark** — the newest verified issuance it has read, ties broken on the greater key hex —
//! and only the key at the mark is current. The mark only rises: once a newer record is read, a later
//! overwrite of it (by LWW, by anti-entropy carrying an older genuine copy, or by a member writing
//! garbage) cannot lower it, so a superseded key stays refused.
//!
//! ## Restart and budget
//!
//! The mark is kept in memory and, under `[persistence]`, appended to a node-local journal
//! (`identity/client-certs.journal`), one record per supersession per principal — two at the gateway that
//! published it, which also journals the record it republishes, so about 32 supersessions there — the revocation
//! ledger's pattern, with its own line in the budget: [`JOURNAL_PER_PRINCIPAL`] records per principal and
//! [`JOURNAL_TOTAL`] in all. A principal past its budget is **saturated**: its mark still rises in this
//! process, but after a restart it trusts only the newest record it can see (stated, as the ledger's
//! saturated node trusts only its newest anchored key). Without `[persistence]` the mark lives only in
//! this process, so after a restart a hidden newer record lets an older key back until the newer one is
//! read again — the exit is stated *under `[persistence]`*.
//!
//! ## Republishing
//!
//! The gateway that published a record keeps it (in memory, and journaled under `[persistence]` only when it changes,
//! inside the same budget as the marks) and writes it again when it is missing or overwritten — but not over a valid
//! certificate for the same key issued at or after its own — unless the principal's mark has risen past it — so a node that joins later, or
//! restarts without `[persistence]`, still reads the newer certificate. A record whose publisher is gone for good and
//! which every remaining node has lost is not restored.
//!
//! ## Cost
//!
//! `refresh` scans the prefix once, grouped by principal, and checks each distinct certificate's chain once while it
//! is cached by digest; it is single-flight. A certificate whose serial carries no readable issuance is never counted.
//!
//! ## Consent certificates (identity-and-lifecycle I7, H1)
//!
//! The same fold reads a developer's **consent** certificates — `mycelium-consent://{issuer}/{name}` over a P-256 key
//! with its grade (`mycelium_core::tls::consent_identity`) — under their **own principal**, `consent:{issuer}/{name}`,
//! beside the service's `token:{issuer}/{name}`. Each principal keeps its own mark, so no consent certificate
//! supersedes a `token:` key and no `token:` certificate supersedes a consent key (H1). A consent record's path names
//! the key as the **uncompressed X9.63 point**, 130 hex digits, which its length tells from an Ed25519 key's 64; inside
//! the fold a consent key is known by the SHA-256 of that point, so a mark and the journal keep their 32-byte form and
//! an older binary decodes the journal unchanged (it reads a consent principal's entries as a principal it is never
//! asked about). A consent key is **never fed** to an execution authority's external-issuer set
//! ([`feed_client_keys`] feeds `token:` principals only): it decides grants, and never proves possession of one.
//! [`client_key_standing`] answers for `token:` principals only and [`consent_key_standing`] for `consent:` ones.
//!
//! Lock-free (papaya and atomics): no lock-order row.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use mycelium_core::tls::CertSpan;

use super::TaskCtx;

/// KV namespace of client certificate records: `sys/client-cert/{principal-hex}/{key-hex}`.
pub const CLIENT_CERT_PREFIX: &str = "sys/client-cert/";
/// Journal records (`Raised` and `Published`) per principal before the principal is saturated: 64 supersessions at
/// a node that only reads records, about 32 at the gateway that publishes them.
pub(crate) const JOURNAL_PER_PRINCIPAL: usize = 64;
/// Journal records in all before every further principal is saturated.
pub(crate) const JOURNAL_TOTAL: usize = 65_536;
/// Distinct certificates whose parse and chain verdict are cached; past it the cache is cleared, never grown.
const CERT_CACHE_MAX: usize = 4_096;
/// The skew a certificate's issuance may run ahead of this node's wall clock when `max_clock_drift_ms` is 0.
const DEFAULT_SKEW_MS: u64 = 300_000;

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// The record path of `principal`'s certificate for `key`.
pub fn client_cert_key(principal: &str, key: &[u8; 32]) -> String {
    format!("{CLIENT_CERT_PREFIX}{}/{}", hex(principal.as_bytes()), hex(key))
}

/// The record path of a consent principal's certificate for its P-256 `point` (identity-and-lifecycle I7): the
/// point's 130 hex digits, uncompressed X9.63, as the path's key segment.
pub fn consent_cert_key(principal: &str, point: &[u8; 65]) -> String {
    format!("{CLIENT_CERT_PREFIX}{}/{}", hex(principal.as_bytes()), hex(point))
}

/// Whether `principal` is a consent principal (`consent:{issuer}/{name}`, I7) rather than a service's `token:` one.
fn is_consent(principal: &str) -> bool {
    principal.starts_with("consent:")
}

/// How the fold knows a consent key: the SHA-256 of its point, so a mark stays 32 bytes (I7).
fn consent_key_id(point: &[u8; 65]) -> [u8; 32] {
    Sha256::digest(point).into()
}

/// The key a record path's last segment names, as the fold knows it, by the principal's kind: 64 hex digits (an
/// Ed25519 key) for a `token:` principal, 130 (an uncompressed P-256 point, `04` first) for a `consent:` one. `None`
/// for any other length or a kind mismatch.
fn parse_path_key(principal: &str, s: &str) -> Option<[u8; 32]> {
    if !is_consent(principal) {
        return parse_hex32(s);
    }
    if s.len() != 130 || !s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return None;
    }
    let mut point = [0u8; 65];
    for (i, o) in point.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    (point[0] == 0x04).then(|| consent_key_id(&point))
}

/// What a client or consent certificate names, read without the chain: its principal, its key as the fold knows it,
/// the record path's key segment, its issuance, and (for consent) its grade. A certificate is at most one of the two:
/// each reader refuses the other's scheme.
struct Named {
    principal: String,
    key: [u8; 32],
    key_hex: String,
    /// When its key was first certified for the principal, and when this certificate was issued.
    at: Option<(u64, u64)>,
    grade: Option<mycelium_core::tls::ConsentGrade>,
}

impl Named {
    fn mark(&self) -> Option<Mark> {
        self.at.map(|(issued, serial)| Mark { issued, key: self.key, serial })
    }
}

fn named(der: &[u8]) -> Option<Named> {
    if let Some(id) = mycelium_core::tls::client_identity(der) {
        return Some(Named { principal: id.principal(), key: id.key, key_hex: hex(&id.key), at: id.first_issued_ms.zip(id.issued_ms), grade: None });
    }
    let id = mycelium_core::tls::consent_identity(der)?;
    Some(Named { principal: id.principal(), key: consent_key_id(&id.point), key_hex: hex(&id.point), at: id.first_issued_ms.zip(id.issued_ms), grade: Some(id.grade) })
}

/// A principal's newest verified key, by when the CA **first** certified it (ms), so a certificate made again for an old
/// key never puts it back in front; then by the key, and last by the issue of the certificate that says so (its serial, ms),
/// which tells two certificates of one key apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct Mark {
    pub(crate) issued: u64,
    pub(crate) key: [u8; 32],
    /// Not in the journal: read again from the certificate beside the mark there.
    #[serde(skip)]
    pub(crate) serial: u64,
}

/// One journal record: a principal's mark rose to this, the principal was saturated, or this gateway published a
/// record it republishes.
#[derive(Serialize, Deserialize)]
enum JournalEntry {
    /// Written before identity-and-lifecycle I2's PR 2a; still decoded. A mark restored from it has no certificate and
    /// holds as before until the first change of roots ([`HeldMark`]).
    Raised { principal: String, mark: Mark },
    Saturated { principal: String },
    Published { principal: String, path: String, der: Vec<u8> },
    /// A mark **with the certificate that raised it** (I2, #768's M4), appended in place of `Raised` from this release
    /// on, so a mark restored at start can be re-judged against new roots. Last, so the variants before it keep their
    /// encoding; an older binary skips it with its "did not decode" warning (the downgrade the upgrade note states).
    RaisedWithCert { principal: String, mark: Mark, der: Vec<u8> },
}

/// A principal's mark and the certificate that raised it (identity-and-lifecycle I2, #768's M4). The mark is the floor —
/// it only rises — and the key at it is **current only while its certificate still verifies** against this node's
/// roots: a mark whose certificate fails them reads `Unknown`, never `Current`. A mark restored from a pre-I2 `Raised`
/// entry has no certificate: it holds as before while this node trusts the roots it started with and legacy is open,
/// and is re-established, its certificate attached, as soon as a fold reads a verifying record for it — after a change
/// of roots it reads `Unknown` until one is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeldMark {
    pub(crate) mark: Mark,
    der: Option<Arc<[u8]>>,
}

/// What one certificate says, once its chain is checked: cached by its digest.
#[derive(Clone)]
struct Facts {
    principal: String,
    key: [u8; 32],
    mark: Option<Mark>,
}

/// Where a client key stands for a principal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientKeyStanding {
    /// The principal's newest verified certificate is for this key.
    Current,
    /// A verified certificate for this key exists, but a newer one for the principal has been read.
    Superseded,
    /// No verified certificate for this key under this principal (none on record, not the fleet CA's,
    /// another principal's, or issued in the future beyond the skew bound).
    Unknown,
}

/// What this node keeps between client-cert folds. Lock-free (papaya and atomics).
#[derive(Default)]
pub(crate) struct ClientCertLedger {
    pub(super) marks: papaya::HashMap<String, HeldMark>,
    /// The parse and chain verdict per distinct certificate (by SHA-256), bounded by [`CERT_CACHE_MAX`],
    /// each tagged with the roots generation it was judged under (identity-and-lifecycle I2, R4): a
    /// verdict of an older generation is a miss.
    /// Each verdict also stands only while the clock is on the same side of the certificate's dates ([`CertSpan`]): an expiry is
    /// judged in-process as a restart judges it (I2, #805's review F3), and a clock that was wrong leaves no refusal behind.
    cert_cache: papaya::HashMap<[u8; 32], (u64, CertSpan, Option<Facts>)>,
    /// The records this gateway published, newest per principal, `(path, der)`: republished when missing or
    /// overwritten, as `revocation.rs` republishes a node's own records.
    published: papaya::HashMap<String, (String, Vec<u8>)>,
    /// The fold runs one at a time, and answers tickets ([`fold_ticket`], [`refresh_answers`]).
    fold: super::single_flight::SingleFlight,
    journal: arc_swap::ArcSwapOption<super::journal::Journal>,
    journaled: papaya::HashMap<String, usize>,
    journaled_total: AtomicUsize,
    saturated: papaya::HashSet<String>,
    /// Records ignored because their issuance was past the wall clock plus the skew bound.
    pub(crate) future: AtomicU64,
    /// Supersessions the journal could not take (full, or this node without `[persistence]` never counts).
    pub(crate) journal_refused: AtomicU64,
    /// Store scans the folds made (one per `refresh`, one per single-principal fold).
    pub(crate) scans: AtomicU64,
    /// CA chain checks run (once per distinct certificate while it is cached).
    pub(crate) chain_checks: AtomicU64,
    /// Records ignored because their certificate carried no readable issuance.
    pub(crate) no_issuance: AtomicU64,
    /// Consent certificates ignored only because of their grade's OID (identity-and-lifecycle I7, #800's review finding
    /// 1): the retired documentation-PEN arc, which no build reads, or a closed gate. A node fails closed on them, and
    /// counts each **only once its chain verifies to a fleet CA root** (#919's review): a self-signed one is not counted.
    pub(crate) provisional_grade: AtomicU64,
    /// Decisions refused because a current consent key's certificate — the one its principal's mark names — was not
    /// at the key's path, so its grade could not be read (identity-and-lifecycle I7; `consent_key_grade`).
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    pub(crate) grade_unread: AtomicU64,
    /// Consent decisions refused at the decision routes because the grade of the certificate read here (and named in
    /// the signed body) is not the one this gateway's `gateway_consent_principals` entry accepts (the maintainer's
    /// decision of 2026-11-17): an older certificate at the key's path on a node that never read the newer one, or an
    /// entry not updated after a re-certification.
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    pub(crate) grade_not_accepted: AtomicU64,
}

impl std::fmt::Debug for ClientCertLedger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientCertLedger").field("principals", &self.marks.len()).finish()
    }
}

impl ClientCertLedger {
    /// Load the journal at `path` and open it for appends. Run once at start, before the first fold.
    pub(crate) fn open_journal(&self, path: &std::path::Path) -> std::io::Result<()> {
        let existing = if path.exists() { super::journal::read_journal(path)? } else { Vec::new() };
        for bytes in existing {
            match mycelium_core::serde_fixint::from_slice::<JournalEntry>(&bytes) {
                Ok(JournalEntry::Raised { principal, mark }) => {
                    self.raise_in_memory(&principal, mark, None);
                    self.count_journaled(&principal);
                }
                Ok(JournalEntry::RaisedWithCert { principal, mark, der }) => {
                    let serial = published_mark(&der).map_or(0, |m| m.serial);
                    self.raise_in_memory(&principal, Mark { serial, ..mark }, Some(Arc::from(der)));
                    self.count_journaled(&principal);
                }
                Ok(JournalEntry::Saturated { principal }) => {
                    self.saturated.pin().insert(principal);
                }
                // Spawned appends can land out of order, so the newest by (issuance, key) is kept, not the last.
                Ok(JournalEntry::Published { principal, path, der }) => {
                    self.count_journaled(&principal);
                    let Some(m) = published_mark(&der) else { continue };
                    self.published.pin().compute(principal, |existing| match existing {
                        Some((_, (_, held))) if published_mark(held).is_some_and(|h| h >= m) => papaya::Operation::Abort(()),
                        _ => papaya::Operation::Insert((path.clone(), der.clone())),
                    });
                }
                Err(_) => tracing::warn!(journal = %path.display(), "client-cert journal: an entry did not decode; skipped"),
            }
        }
        let j = super::journal::Journal::open(path, "identity/client-certs")?;
        self.journal.store(Some(j));
        Ok(())
    }

    /// The journal, while it is open.
    #[cfg(feature = "compliance")]
    pub(crate) fn journal(&self) -> Option<Arc<super::journal::Journal>> {
        self.journal.load_full()
    }

    /// Release the journal (shutdown, or a refused start): its ownership lock goes with the last handle — returned, so
    /// a caller can wait for an append still holding one to finish (#1069).
    pub(crate) fn close_journal(&self) -> Option<Arc<super::journal::Journal>> {
        self.journal.swap(None)
    }

    /// Raise `principal`'s mark to `to` if `to` is newer, in memory only — or, at the same mark, attach `der` to a mark
    /// that holds no certificate (a pre-I2 `Raised` entry re-established from a verifying record). Returns whether it
    /// changed. Retry-safe `compute`: two folds never lower each other's mark.
    fn raise_in_memory(&self, principal: &str, to: Mark, der: Option<Arc<[u8]>>) -> bool {
        let mut changed = false;
        self.marks.pin().compute(principal.to_string(), |existing| match existing {
            Some((_, h)) if h.mark > to || (h.mark == to && (h.der.is_some() || der.is_none())) => {
                changed = false;
                papaya::Operation::Abort(())
            }
            _ => {
                changed = true;
                papaya::Operation::Insert(HeldMark { mark: to, der: der.clone() })
            }
        });
        changed
    }

    fn append(&self, entry: JournalEntry) {
        let Some(j) = self.journal.load_full() else { return };
        let Ok(bytes) = mycelium_core::serde_fixint::to_vec(&entry) else { return };
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        rt.spawn(async move {
            if let Err(e) = j.append(bytes).await {
                tracing::warn!(error = %e, "client-cert journal: append failed; the supersession still holds in this process");
            }
        });
    }

    fn count_journaled(&self, principal: &str) {
        self.journaled.pin().update_or_insert(principal.to_string(), |n| n + 1, 1);
        self.journaled_total.fetch_add(1, Ordering::Relaxed);
    }

    /// Journal `entry` for `principal` within the budget — [`JOURNAL_PER_PRINCIPAL`] records per principal,
    /// [`JOURNAL_TOTAL`] in all, `Raised` and `Published` alike. Past it the principal is saturated (recorded once).
    fn journal_within_budget(&self, principal: &str, entry: JournalEntry) {
        if self.journal.load().is_none() {
            return;
        }
        let per = self.journaled.pin().get(principal).copied().unwrap_or(0);
        if per >= JOURNAL_PER_PRINCIPAL || self.journaled_total.load(Ordering::Relaxed) >= JOURNAL_TOTAL {
            self.journal_refused.fetch_add(1, Ordering::Relaxed);
            if self.saturated.pin().insert(principal.to_string()) {
                tracing::warn!(%principal, "client-cert journal full for this principal: after a restart it trusts only its newest visible certificate");
                self.append(JournalEntry::Saturated { principal: principal.to_string() });
            }
            return;
        }
        self.count_journaled(principal);
        self.append(entry);
    }

    /// Raise `principal`'s mark to `to`, raised by the certificate `der`, journaling the rise with its certificate
    /// (`RaisedWithCert`, I2's M4) when there is room (and a journal).
    fn raise(&self, principal: &str, to: Mark, der: &[u8]) {
        if self.raise_in_memory(principal, to, Some(Arc::from(der))) {
            self.journal_within_budget(principal, JournalEntry::RaisedWithCert { principal: principal.to_string(), mark: to, der: der.to_vec() });
        }
    }

    /// Hold `(path, der)` as `principal`'s published record and journal it — only when it is newer than the one held
    /// (by issuance, then key), so publishing the same certificate again changes nothing and appends nothing.
    fn hold_published(&self, principal: &str, path: String, der: Vec<u8>) {
        let Some(m) = published_mark(&der) else { return };
        let mut changed = false;
        self.published.pin().compute(principal.to_string(), |existing| match existing {
            Some((_, (_, held))) if published_mark(held).is_some_and(|h| h >= m) => {
                changed = false;
                papaya::Operation::Abort(())
            }
            _ => {
                changed = true;
                papaya::Operation::Insert((path.clone(), der.clone()))
            }
        });
        if changed {
            self.journal_within_budget(principal, JournalEntry::Published { principal: principal.to_string(), path, der });
        }
    }

    /// `principal`'s mark — the floor, whether or not its certificate still verifies — if any record of it has been
    /// read. What supersession is ordered by; what a key's **standing** is read from is [`current_mark`].
    pub(crate) fn mark(&self, principal: &str) -> Option<Mark> {
        self.marks.pin().get(principal).map(|h| h.mark)
    }

    /// `principal`'s held mark, with its certificate.
    fn held(&self, principal: &str) -> Option<HeldMark> {
        self.marks.pin().get(principal).cloned()
    }
}

/// A held record's order: its certificate's issuance and key, read without the chain (the door checked it).
fn published_mark(der: &[u8]) -> Option<Mark> {
    named(der)?.mark()
}

fn skew_ms(ctx: &TaskCtx) -> u64 {
    match ctx.config.max_clock_drift_ms {
        0 => DEFAULT_SKEW_MS,
        d => d,
    }
}

/// Judge one certificate: issued by the fleet CA (the chain alone), a client certificate for exactly
/// `principal` and `expect` (the key its path names), issued no later than the wall clock plus the skew
/// bound. `Some(mark)` for one that counts.
pub(crate) fn judge(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, principal: &str, der: &[u8], expect: Option<[u8; 32]>) -> Option<Mark> {
    let f = facts(&ctx.client_certs, tls, der)?;
    if f.principal != principal || expect.is_some_and(|k| k != f.key) {
        return None;
    }
    // It does not say when its key was first certified, or when it was issued: it cannot be ordered, so it never counts.
    let Some(mark) = f.mark else {
        ctx.client_certs.no_issuance.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(%principal, "client certificate that does not say when it was issued and its key first certified: ignored");
        return None;
    };
    // Time-dependent, so checked on every judgment rather than cached.
    if mark.serial > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx)) {
        ctx.client_certs.future.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(%principal, issued_ms = mark.serial, "client certificate issued in the future beyond the skew bound: ignored");
        return None;
    }
    Some(mark)
}

/// Whether `held` — `principal`'s mark — still stands (identity-and-lifecycle I2, #768's M4): its certificate is judged
/// again against this node's roots now (cached per roots generation), and must raise exactly this mark. A mark with no
/// certificate (a pre-I2 `Raised` entry) stands only while this node has never changed its roots in this process and
/// legacy is open: after a change of roots, or on a node trusting only successor roots, it reads as not standing until a
/// fold re-establishes it from a verifying record.
fn mark_stands(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, principal: &str, held: &HeldMark) -> bool {
    match &held.der {
        Some(der) => judge(ctx, tls, principal, der, Some(held.mark.key)).is_some_and(|m| m == held.mark),
        None => tls.roots_generation() == 0 && !ctx.key_standing.legacy_closed(),
    }
}

/// `principal`'s mark **when it stands** — its certificate still verifies against this node's roots (I2, #768's M4).
/// What every reader of a client's standing reads: the possession check's current key, the replay window's current
/// key, the grant doors' "a certificate on record here". A mark whose certificate fails the roots is no current key.
pub(crate) fn current_mark(ctx: &TaskCtx, principal: &str) -> Option<Mark> {
    let tls = ctx.tls.get()?;
    let held = ctx.client_certs.held(principal)?;
    mark_stands(ctx, tls, principal, &held).then_some(held.mark)
}

/// The parse and the CA chain check of `der`, once per distinct certificate (a member can write one certificate under
/// many paths, or many principals' worth of foreign ones): cached by digest, the cache cleared when full. Only a
/// client certificate the fleet CA issued has facts.
///
/// Re-judged when the roots change (identity-and-lifecycle I2, R4), as `revocation.rs`'s `cert_facts` is: a verdict
/// carries the roots generation read before the chain check, and one of an older generation is a miss.
fn facts(ledger: &ClientCertLedger, tls: &mycelium_core::tls::NodeTls, der: &[u8]) -> Option<Facts> {
    facts_with(ledger, tls, der, || {})
}

/// [`facts`], running `between` after the judgment and before its verdict is cached (the I2 exit-18 plant).
/// Empty the certificate cache — what clearing it at a change of roots would do (I2's roots-generation tests).
#[cfg(test)]
pub(super) fn clear_cert_cache_for_test(ledger: &ClientCertLedger) {
    ledger.cert_cache.pin().clear();
}

/// Whether [`facts_with`] gives `der` facts (I2's roots-generation tests).
#[cfg(test)]
pub(super) fn client_verdict_for_test(ledger: &ClientCertLedger, tls: &mycelium_core::tls::NodeTls, der: &[u8], between: impl FnOnce()) -> bool {
    facts_with(ledger, tls, der, between).is_some()
}

fn facts_with(ledger: &ClientCertLedger, tls: &mycelium_core::tls::NodeTls, der: &[u8], between: impl FnOnce()) -> Option<Facts> {
    let digest: [u8; 32] = Sha256::digest(der).into();
    let now = mycelium_core::sim_seam::wall_now_ms();
    if let Some((generation, span, hit)) = ledger.cert_cache.pin().get(&digest)
        && *generation == tls.roots_generation()
        && span.holds(now)
    {
        return hit.clone();
    }
    let (generation, found) = match named(der) {
        Some(id) => {
            ledger.chain_checks.fetch_add(1, Ordering::Relaxed);
            let (generation, verified) = tls.verify_member_cert_at(der, now);
            (generation, verified.then(|| Facts { mark: id.mark(), key: id.key, principal: id.principal }))
        }
        None => {
            // Counted only once the fleet CA is shown to have issued it (#919's review): a record any member writes,
            // self-signed, must not move the counter an operator reads as "a certificate of ours to re-issue".
            if mycelium_core::tls::consent_identity_closed_by_provisional_oid(der) {
                ledger.chain_checks.fetch_add(1, Ordering::Relaxed);
                let (generation, verified) = tls.verify_member_cert_at(der, now);
                if verified {
                    ledger.provisional_grade.fetch_add(1, Ordering::Relaxed);
                    tracing::warn!("consent certificate whose grade this build does not read (the retired documentation-PEN arc, or a closed gate): ignored");
                }
                (generation, None)
            } else {
                (tls.roots_generation(), None)
            }
        }
    };
    between();
    let cache = ledger.cert_cache.pin();
    if cache.len() >= CERT_CACHE_MAX {
        cache.clear();
    }
    cache.insert(digest, (generation, CertSpan::of(der, now), found.clone()));
    found
}

/// Fold one principal's records: judge each, raise the mark to the newest that counts, and return the
/// verified issuance of every key seen this fold.
fn fold(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls, principal: &str) -> HashMap<[u8; 32], u64> {
    let prefix = format!("{CLIENT_CERT_PREFIX}{}/", hex(principal.as_bytes()));
    let mut seen: HashMap<[u8; 32], u64> = HashMap::new();
    let mut newest: Option<(Mark, Vec<u8>)> = None;
    // Every record is judged: a cap here would let a member's junk records, sorted ahead of the newer genuine one,
    // keep it from ever raising the mark. Each distinct certificate's chain is checked once (`facts`, by digest), so
    // a fold costs one scan of the principal's records and a chain check per certificate not yet seen.
    ctx.client_certs.scans.fetch_add(1, Ordering::Relaxed);
    for (path, der) in mycelium_core::store::scan_kv_prefix(&ctx.kv_state, &prefix) {
        let Some(expect) = path.rsplit('/').next().and_then(|k| parse_path_key(principal, k)) else { continue };
        if let Some(m) = judge(ctx, tls, principal, &der, Some(expect)) {
            let e = seen.entry(m.key).or_insert(m.issued);
            *e = (*e).max(m.issued);
            if newest.as_ref().is_none_or(|(n, _)| m > *n) {
                newest = Some((m, der.to_vec()));
            }
        }
    }
    if let Some((mark, der)) = newest {
        ctx.client_certs.raise(principal, mark, &der);
        feed_client_keys(ctx);
    }
    seen
}

/// Where the Ed25519 `key` stands for the service principal `principal` (`token:{issuer}/{name}`): folds the
/// principal's records first, so a newer record read now supersedes at once. After a restart the mark is the newest
/// the journal held and the store shows; for a saturated principal the journal stopped at its budget, so a newer mark
/// reached later lives in this process only. A `consent:` principal is always `Unknown` here (identity-and-lifecycle
/// I7, H1): its keys are P-256 and its standing is [`consent_key_standing`]'s, so no `cs`, possession or other
/// Ed25519 check that asks this can be answered for a consent principal.
pub fn client_key_standing(ctx: &TaskCtx, principal: &str, key: &[u8; 32]) -> ClientKeyStanding {
    if is_consent(principal) {
        return ClientKeyStanding::Unknown;
    }
    standing(ctx, principal, key)
}

/// Where the P-256 `point` stands for the consent principal `principal` (`consent:{issuer}/{name}`,
/// identity-and-lifecycle I7): the same fold and mark as [`client_key_standing`], within the consent principal only,
/// so a newer consent certificate supersedes the older consent key (P6) and nothing across the `token:` principal
/// (H1). Any other principal is `Unknown`.
pub fn consent_key_standing(ctx: &TaskCtx, principal: &str, point: &[u8; 65]) -> ClientKeyStanding {
    if !is_consent(principal) {
        return ClientKeyStanding::Unknown;
    }
    standing(ctx, principal, &consent_key_id(point))
}

/// A consent key's grade, and the certificate it was read from: the one the principal's mark names.
#[cfg(feature = "gateway")]
pub(crate) struct GradeRead {
    pub(crate) grade: mycelium_core::tls::ConsentGrade,
    /// The certificate's issuance (ms): the mark's.
    pub(crate) issued_ms: u64,
    /// The SHA-256 of the certificate's DER, lower-case hex.
    pub(crate) sha256: String,
}

/// Where `point` stands for the consent principal `principal`, and — when it is [`Current`](ClientKeyStanding::Current)
/// — **the grade of the certificate at the principal's mark** (identity-and-lifecycle I7, H2): the grade a decision
/// signed by that key is checked against and recorded with.
///
/// The grade is read from the record at the key's own path, judged again here (the fleet CA's chain, the path's
/// principal and key, the issuance bound), and counted **only if that certificate is the one the mark names** — the
/// same key and the same issue. One key can hold two certificates with different grades (a re-issue over the same public
/// key), and any member can write the older one back at the path: its grade is then not the current one's, the
/// answer is `(Current, None)`, the decision is refused and the read is counted (`grade_unread`) — absence fails
/// closed (the owner-signed rule), until the newer certificate is republished.
#[cfg(feature = "gateway")]
pub(crate) fn consent_key_grade(ctx: &TaskCtx, principal: &str, point: &[u8; 65]) -> (ClientKeyStanding, Option<GradeRead>) {
    let standing = consent_key_standing(ctx, principal, point);
    if standing != ClientKeyStanding::Current {
        return (standing, None);
    }
    let grade = (|| {
        let tls = ctx.tls.get()?;
        let mark = ctx.client_certs.mark(principal)?;
        let der = mycelium_core::ops::kv_get(ctx, &consent_cert_key(principal, point))?;
        let judged = judge(ctx, tls, principal, &der, Some(consent_key_id(point)))?;
        if judged != mark {
            return None;
        }
        let sha256 = hex(&Sha256::digest(&der));
        mycelium_core::tls::consent_identity(&der).map(|id| GradeRead { grade: id.grade, issued_ms: mark.serial, sha256 })
    })();
    if grade.is_none() {
        ctx.client_certs.grade_unread.fetch_add(1, Ordering::Relaxed);
        tracing::warn!(%principal, "the consent certificate at the principal's mark is not at its key's path: its grade is unread and a decision signed by the key is refused");
    }
    (standing, grade)
}

fn standing(ctx: &TaskCtx, principal: &str, key: &[u8; 32]) -> ClientKeyStanding {
    let Some(tls) = ctx.tls.get() else { return ClientKeyStanding::Unknown };
    let seen = fold(ctx, tls, principal);
    let Some(held) = ctx.client_certs.held(principal) else { return ClientKeyStanding::Unknown };
    if held.mark.key == *key {
        // I2 (#768's M4): the key at the mark is current only while the mark's certificate still verifies.
        return if mark_stands(ctx, tls, principal, &held) { ClientKeyStanding::Current } else { ClientKeyStanding::Unknown };
    }
    // Below the mark: superseded while its verified record is visible, unknown once it is gone — never current.
    if seen.contains_key(key) {
        ClientKeyStanding::Superseded
    } else {
        ClientKeyStanding::Unknown
    }
}

/// Re-fold every principal with a record in the store, then republish this gateway's own records — run when a
/// record under [`CLIENT_CERT_PREFIX`] changes, at start and periodically, so a newer certificate raises the mark
/// when it arrives rather than when its key is next asked about. **One** scan of the prefix, grouped by principal,
/// whatever the number of principals; each distinct certificate's chain checked once while cached. Single-flight: a
/// call while one runs makes that one run again ([`super::single_flight::SingleFlight`], as the revocation fold).
pub(crate) fn refresh(ctx: &TaskCtx) {
    ctx.client_certs.fold.run(|| {
        refresh_once(ctx);
        true
    });
}

/// A ticket for a client fold that **starts after** this call; [`refresh_answers`] until it is `true` (what
/// `GossipAgent::change_roots` waits on, so the client marks are re-judged under the new roots before it returns —
/// #822's review, C: one `refresh` returned at once while another thread's client fold ran).
pub(crate) fn fold_ticket(ctx: &TaskCtx) -> u64 {
    ctx.client_certs.fold.ticket()
}

/// [`refresh`], then whether `ticket` is answered by a client fold that started after it, on any thread. A caller that
/// runs the fold itself leaves once its ticket is answered, handing the run to the next asker
/// ([`super::single_flight::SingleFlight::run_for`], as the revocation fold).
pub(crate) fn refresh_answers(ctx: &TaskCtx, ticket: u64) -> bool {
    ctx.client_certs.fold.run_for(ticket, || {
        refresh_once(ctx);
        true
    });
    ctx.client_certs.fold.answered(ticket)
}

/// Fold until a client fold that started after this call has run (the tests; bounded at 30 s).
#[cfg(test)]
pub(crate) fn refresh_through_for_test(ctx: &TaskCtx) {
    let ticket = fold_ticket(ctx);
    let t = std::time::Instant::now();
    while !refresh_answers(ctx, ticket) {
        assert!(t.elapsed() < std::time::Duration::from_secs(30), "no client-certificate fold answered in 30 s");
        std::thread::yield_now();
    }
}

fn refresh_once(ctx: &TaskCtx) {
    let Some(tls) = ctx.tls.get() else { return };
    ctx.client_certs.scans.fetch_add(1, Ordering::Relaxed);
    let mut newest: std::collections::BTreeMap<String, (Mark, Vec<u8>)> = std::collections::BTreeMap::new();
    for (path, der) in mycelium_core::store::scan_kv_prefix(&ctx.kv_state, CLIENT_CERT_PREFIX) {
        let Some(rest) = path.strip_prefix(CLIENT_CERT_PREFIX) else { continue };
        let Some((phex, khex)) = rest.split_once('/') else { continue };
        let Some(principal) = decode_principal_hex(phex) else { continue };
        let Some(expect) = parse_path_key(&principal, khex) else { continue };
        if let Some(m) = judge(ctx, tls, &principal, &der, Some(expect)) {
            match newest.get(&principal) {
                Some((n, _)) if *n >= m => {}
                _ => {
                    newest.insert(principal, (m, der.to_vec()));
                }
            }
        }
    }
    for (principal, (mark, der)) in newest {
        ctx.client_certs.raise(&principal, mark, &der);
    }
    republish_own(ctx);
    feed_client_keys(ctx);
}

/// Republish each record this gateway published that is missing from the store or holds other bytes, unless the
/// principal's mark has since risen past it (another gateway published a newer one). Returns how many.
pub(crate) fn republish_own(ctx: &TaskCtx) -> usize {
    let Some(tls) = ctx.tls.get() else { return 0 };
    let mut n = 0;
    for (principal, (path, der)) in ctx.client_certs.published.pin().iter() {
        let key = path.rsplit('/').next().and_then(|k| parse_path_key(principal, k));
        if ctx.client_certs.mark(principal).is_some_and(|m| Some(m.key) != key) {
            continue;
        }
        let Some(own) = published_mark(der) else { continue };
        let stored = mycelium_core::ops::kv_get(ctx, path);
        if stored.as_deref() == Some(der.as_slice()) {
            continue;
        }
        // Another certificate for the same key that the fold would count, issued at or after ours (the CA certified the
        // key twice), is left alone: comparing bytes would have two gateways rewrite each other forever. The fold's own
        // judgment, skew bound included, so a far-future certificate planted at the path does not stop the restore.
        if let Some(stored) = stored
            && judge(ctx, tls, principal, &stored, key).is_some_and(|m| m >= own)
        {
            continue;
        }
        {
            let _ = super::helpers::kv_set(ctx, Arc::from(path.as_str()), bytes::Bytes::from(der.clone()));
            n += 1;
        }
    }
    if n > 0 {
        tracing::warn!(records = n, "republished client certificate records this gateway published (missing or overwritten)");
    }
    n
}

fn decode_principal_hex(s: &str) -> Option<String> {
    if s.is_empty() || !s.len().is_multiple_of(2) || s.len() > 2 * 300 || !s.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect();
    String::from_utf8(bytes?).ok()
}

/// Why a client certificate was not published.
#[derive(Debug, PartialEq, Eq)]
pub enum PublishRefusal {
    /// This node has no `[tls]`, so it holds no CA anchor to judge the chain by.
    NoTls,
    /// Not a client certificate: no `mycelium-client://{issuer}/{name}` name over an Ed25519 key, and no
    /// `mycelium-consent://{issuer}/{name}` name over a P-256 key with a grade (I7), or a node's name beside either.
    NotAClientCertificate,
    /// The fleet CA did not issue it, or it is not valid now.
    NotIssuedByTheFleetCa,
    /// Its issuance is past the wall clock plus the skew bound.
    IssuedInTheFuture,
    /// It does not say when it was issued (its serial) or when its key was first certified (the extension
    /// `1.3.6.1.4.1.67762.3.1`), as one from general PKI tooling does not: it could not be ordered against the principal's
    /// other certificates.
    NoReadableIssuance,
    /// A newer certificate for the principal has already been read: publishing this one would change nothing.
    Superseded,
    /// A consent certificate this build does not read only because of its grade's OID (identity-and-lifecycle I7,
    /// #800's review finding 1): its grade under the retired documentation-PEN arc `1.3.6.1.4.1.32473.7.1`, which no
    /// build reads, or a gate closed for the registered one. It is not published.
    ProvisionalConsentGrade,
}

impl std::fmt::Display for PublishRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoTls => "no_tls",
            Self::NotAClientCertificate => "not_a_client_certificate",
            Self::NotIssuedByTheFleetCa => "not_issued_by_the_fleet_ca",
            Self::IssuedInTheFuture => "issued_in_the_future",
            Self::NoReadableIssuance => "no_readable_issuance",
            Self::Superseded => "superseded",
            Self::ProvisionalConsentGrade => "consent_grade_oid_provisional",
        })
    }
}

/// What a published client or consent certificate says.
#[derive(Debug)]
pub struct Published {
    pub principal: String,
    /// The key as the fold knows it: a client's Ed25519 key — or, for a consent certificate (I7), **the SHA-256 of the
    /// P-256 point, not a key**: read `key_hex` for the point itself.
    pub key: [u8; 32],
    /// The record path's key segment: the Ed25519 key's 64 hex digits, or the consent key's point's 130 (I7).
    pub key_hex: String,
    /// When this certificate was issued, ms.
    pub issued_ms: u64,
    /// A consent certificate's grade (I7); `None` for a client certificate.
    pub grade: Option<mycelium_core::tls::ConsentGrade>,
}

/// Judge `der` and publish it as its principal's record: the door `POST /gateway/identity/client-cert` calls
/// this. The record is the certificate itself, so any node judges it the same way this one did.
pub fn publish(ctx: &Arc<TaskCtx>, der: &[u8]) -> Result<Published, PublishRefusal> {
    let Some(tls) = ctx.tls.get() else { return Err(PublishRefusal::NoTls) };
    let Some(id) = named(der) else {
        if mycelium_core::tls::consent_identity_closed_by_provisional_oid(der) {
            // Judged and counted only once the fleet CA is shown to have issued it (#919's review): anyone can mint a
            // self-signed certificate under the retired arc, and that is `not_issued_by_the_fleet_ca`, uncounted.
            if !tls.verify_member_cert(der) {
                return Err(PublishRefusal::NotIssuedByTheFleetCa);
            }
            ctx.client_certs.provisional_grade.fetch_add(1, Ordering::Relaxed);
            return Err(PublishRefusal::ProvisionalConsentGrade);
        }
        return Err(PublishRefusal::NotAClientCertificate);
    };
    let principal = id.principal.clone();
    if !tls.verify_member_cert(der) {
        return Err(PublishRefusal::NotIssuedByTheFleetCa);
    }
    let mark = id.mark().ok_or(PublishRefusal::NoReadableIssuance)?;
    if mark.serial > mycelium_core::sim_seam::wall_now_ms().saturating_add(skew_ms(ctx)) {
        return Err(PublishRefusal::IssuedInTheFuture);
    }
    fold(ctx, tls, &principal);
    if ctx.client_certs.mark(&principal).is_some_and(|m| m > mark) {
        return Err(PublishRefusal::Superseded);
    }
    let path = format!("{CLIENT_CERT_PREFIX}{}/{}", hex(principal.as_bytes()), id.key_hex);
    let _ = super::helpers::kv_set(ctx, Arc::from(path.as_str()), bytes::Bytes::copy_from_slice(der));
    ctx.client_certs.raise(&principal, mark, der);
    feed_client_keys(ctx);
    ctx.client_certs.hold_published(&principal, path, der.to_vec());
    Ok(Published { principal, key: id.key, key_hex: id.key_hex, issued_ms: mark.serial, grade: id.grade })
}

/// A pre-I2 `Raised` journal entry — a mark with no certificate — as an older binary wrote it (I2, M4's tests).
#[cfg(test)]
pub(crate) fn raised_entry_for_test(principal: &str, issued: u64, key: [u8; 32]) -> Vec<u8> {
    mycelium_core::serde_fixint::to_vec(&JournalEntry::Raised { principal: principal.into(), mark: Mark { issued, key, serial: 0 } }).unwrap()
}

/// **#805's review F6: the client-certificate journal's entries are pinned**, the pre-I2 `Raised` among them. Each
/// variant encodes to the golden bytes and decodes back; a reader with only the variants before I2's PR 2a refuses
/// `RaisedWithCert` (it skips it, with its warning) and reads the others. Seen failing first with `RaisedWithCert` moved
/// before `Published`.
#[cfg(test)]
#[test]
fn the_client_cert_journal_entries_are_pinned() {
    #[derive(Deserialize)]
    #[allow(dead_code)]
    enum Before { Raised { principal: String, mark: Mark }, Saturated { principal: String }, Published { principal: String, path: String, der: Vec<u8> } }
    let p = "token:fleet/svc".to_string();
    let mark = Mark { issued: 1_700_000_000_123, key: [7u8; 32], serial: 0 };
    let entries = [
        ("Raised", JournalEntry::Raised { principal: p.clone(), mark }),
        ("Saturated", JournalEntry::Saturated { principal: p.clone() }),
        ("Published", JournalEntry::Published { principal: p.clone(), path: "sys/client-cert/aa/bb".into(), der: vec![8, 9] }),
        ("RaisedWithCert", JournalEntry::RaisedWithCert { principal: p.clone(), mark, der: vec![10, 11, 12] }),
    ];
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/persistence/identity-journal-v1/client-certs.hex");
    let golden: Vec<(String, Vec<u8>)> = std::fs::read_to_string(path).unwrap().lines().map(|l| {
        let (name, hex) = l.split_once(' ').unwrap();
        (name.to_string(), (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect())
    }).collect();
    assert_eq!(golden.len(), entries.len(), "one line per variant");
    for ((name, entry), (gname, bytes)) in entries.iter().zip(&golden) {
        assert_eq!(name, gname);
        assert_eq!(&mycelium_core::serde_fixint::to_vec(entry).unwrap(), bytes, "{name} encodes to the golden bytes");
        let back: JournalEntry = mycelium_core::serde_fixint::from_slice(bytes).unwrap();
        assert_eq!(mycelium_core::serde_fixint::to_vec(&back).unwrap(), *bytes, "{name} decodes back");
        let old = mycelium_core::serde_fixint::from_slice::<Before>(bytes);
        assert_eq!(old.is_ok(), *name != "RaisedWithCert", "an older reader reads {name}: {}", old.is_ok());
    }
}

/// A `Published` journal entry, encoded as the ledger writes it (tests build a journal by hand).
#[cfg(test)]
pub(crate) fn published_entry_for_test(principal: &str, path: &str, der: &[u8]) -> Vec<u8> {
    mycelium_core::serde_fixint::to_vec(&JournalEntry::Published { principal: principal.into(), path: path.into(), der: der.to_vec() }).unwrap()
}

#[cfg(test)]
impl ClientCertLedger {
    /// The record path this gateway holds as `principal`'s published record.
    pub(crate) fn published_path_for_test(&self, principal: &str) -> Option<String> {
        self.published.pin().get(principal).map(|(p, _)| p.clone())
    }
}

/// Feed every client principal's current key — the fold's marks — to each registered external-issuer set
/// (identity-and-lifecycle I1): an execution authority then verifies a client holder's possession proof by it. A
/// superseded key is replaced, never kept beside its successor. Run after each fold and when an authority attaches.
/// **`token:` principals only** (I7, H1): a consent principal's key decides grants and never proves possession, so it
/// is never fed — and its mark, the SHA-256 of a P-256 point, is no Ed25519 key.
pub(crate) fn feed_client_keys(ctx: &TaskCtx) {
    let sinks: Vec<crate::knowledge::issuer::SharedExternalIssuers> = ctx.client_key_sinks.pin().values().cloned().collect();
    if sinks.is_empty() {
        return;
    }
    let Some(tls) = ctx.tls.get() else { return };
    let marks: Vec<(String, HeldMark)> =
        ctx.client_certs.marks.pin().iter().filter(|(p, _)| p.starts_with("token:")).map(|(p, m)| (p.clone(), m.clone())).collect();
    for (principal, held) in marks {
        let Some(issuer) = crate::knowledge::IssuerId::new(&principal) else { continue };
        // I2 (#768's M4): a mark whose certificate no longer verifies feeds no key, and the key it fed is withdrawn —
        // a client that lost standing at a change of roots proves possession of nothing.
        let stands = mark_stands(ctx, tls, &principal, &held);
        for sink in &sinks {
            if stands {
                let _ = sink.set_client_key(issuer.clone(), held.mark.issued, held.mark.key);
            } else {
                sink.withdraw_client_key(&issuer, held.mark.issued, held.mark.key);
            }
        }
    }
}
