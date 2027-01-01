//! **This node's own certificate and its end**: taking a renewed one while the node runs, and saying when the one it has is
//! about to end.
//!
//! A certificate made again (`mycelium tls renew`) has the same key, so taking it changes neither what this node signs with nor
//! whom it trusts: only what it presents, and until when its peers believe it. That is why it needs no restart. A **new** key
//! does: the old one is retired at a start.
//!
//! The files are looked at once in each round of the identity upkeep, a minute apart at the defaults. A file that cannot be
//! taken changes nothing: the node goes on with the certificate it has, and says why.

use super::{revocation, TaskCtx};
use crate::error::GossipError;
use mycelium_core::sim_seam::wall_now_ms;
use mycelium_core::tls::{cert_not_after_ms, record_ends_ms, renewed_record, utc, CA_WARN_BEFORE_MS, CERT_RENEW_BEFORE_MS};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

const DAY_MS: u64 = 86_400_000;
/// From how long before its certificate ends a node says so as an error: 14 days.
const SOON_MS: u64 = 14 * DAY_MS;

/// What this node last said about its certificate, so a round says nothing twice.
#[derive(Default)]
pub(crate) struct Said {
    /// Why a file was not taken.
    refused: arc_swap::ArcSwapOption<String>,
    /// What it last warned of, [`End`] as a number, and when, ms. 0 for never.
    warned_of: AtomicU8,
    warned_at: AtomicU64,
    /// When it last warned of the CA's end, ms. 0 for never.
    warned_of_ca_at: AtomicU64,
}

/// Where this node's certificate stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// More than [`CERT_RENEW_BEFORE_MS`] to go.
    Far,
    Near,
    /// [`SOON_MS`] or less.
    Soon,
    /// No peer believes what this node signs any more.
    Past,
}

impl End {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            End::Far => "ok",
            End::Near | End::Soon => "ending",
            End::Past => "ended",
        }
    }

    pub(crate) fn at(ends_ms: u64, now_ms: u64) -> Self {
        if now_ms >= ends_ms {
            End::Past
        } else if ends_ms - now_ms <= SOON_MS {
            End::Soon
        } else if ends_ms - now_ms <= CERT_RENEW_BEFORE_MS {
            End::Near
        } else {
            End::Far
        }
    }
}

/// Whole days until `ends_ms`; negative once it has passed.
pub(crate) fn days_left(ends_ms: u64, now_ms: u64) -> i64 {
    (ends_ms as i64).saturating_sub(now_ms as i64).div_euclid(DAY_MS as i64)
}

/// When the certificate this node presents ends, and where that stands: for `/health` and `/stats`.
#[cfg(feature = "gateway")]
pub(crate) fn own_end(ctx: &TaskCtx) -> Option<(u64, End)> {
    let ends = record_ends_ms(&ctx.tls.get()?.node_record())?;
    Some((ends, End::at(ends, wall_now_ms())))
}

/// One round: take a renewed certificate if there is one, publish it where the published one is about to end, and warn of the end.
pub(crate) fn round(ctx: &TaskCtx) {
    let said = &ctx.identity_ledger.certificate_said;
    match take_renewed(ctx) {
        Ok(None) => said.refused.store(None),
        Ok(Some(ends)) => {
            said.refused.store(None);
            tracing::info!("this node took its renewed certificate, which ends {}", utc(ends));
        }
        Err(e) => {
            let why = e.to_string();
            if said.refused.load().as_deref() != Some(&why) {
                tracing::warn!("this node goes on with the certificate it has: {why}");
                said.refused.store(Some(Arc::new(why)));
            }
        }
    }
    if let Some(tls) = ctx.tls.get() {
        revocation::publish_before_the_published_ends(ctx, tls);
        warn_of_the_end(ctx, &tls.node_record());
        warn_of_the_cas_end(ctx, tls);
    }
}

/// Say, once a day from a year before, that the fleet's CA ends: no certificate lasts longer, and nothing is certified after it.
fn warn_of_the_cas_end(ctx: &TaskCtx, tls: &mycelium_core::tls::NodeTls) {
    let (now, said) = (wall_now_ms(), &ctx.identity_ledger.certificate_said.warned_of_ca_at);
    let Some(ends) = tls.roots_der().iter().filter_map(|root| cert_not_after_ms(root)).max() else { return };
    let at = said.load(Ordering::Relaxed);
    if ends > now.saturating_add(CA_WARN_BEFORE_MS) || (at != 0 && at <= now && now - at < DAY_MS) {
        return;
    }
    said.store(now.max(1), Ordering::Relaxed);
    tracing::warn!(node = %ctx.node_id, "the fleet's CA {} {}: no certificate lasts longer, and none is made or renewed after it. Plan the next CA (docs/operations/cert-rotation.md, When the CA ends)", if ends <= now { "ended" } else { "ends" }, utc(ends));
}

/// Say that `record`, this node's certificate, is about to end or has ended: **at once when that becomes so, and then once a day**; as an error
/// from [`SOON_MS`] before. With the file and the command, or, for a node that renews its own, why it could not: such a node gets here only then,
/// since [`round`] makes the next certificate first. A last time that lies ahead of the clock was read from a wrong one, and holds nothing back.
pub(crate) fn warn_of_the_end(ctx: &TaskCtx, record: &[u8]) {
    let said = &ctx.identity_ledger.certificate_said;
    let Some(ends) = record_ends_ms(record) else { return };
    let now = wall_now_ms();
    let end = End::at(ends, now);
    #[cfg(feature = "metrics")]
    metrics::gauge!("gossip_identity_cert_days_left").set(days_left(ends, now) as f64);
    let (before, at) = (said.warned_of.swap(end as u8 + 1, Ordering::Relaxed), said.warned_at.load(Ordering::Relaxed));
    if end == End::Far || (before == end as u8 + 1 && at <= now && now - at < DAY_MS) {
        return;
    }
    said.warned_at.store(now, Ordering::Relaxed);
    let what_to_do = match ctx.config.tls.as_ref().and_then(|t| t.cert_pem.as_ref()) {
        Some(file) => format!(
            "Renew it on the CA's host: `mycelium tls renew --ca-dir <the CA's directory> <a copy of {}> --out <a new directory> --revocations <list>` \
             (docs/operations/cert-rotation.md, Once a year), and put the new file in its place; a running node needs no restart",
            file.display()
        ),
        None => format!("This node renews its own certificate and could not: {}", said.refused.load().as_deref().map_or("not tried yet", |why| why.as_str())),
    };
    let (node, when, days) = (&ctx.node_id, utc(ends), days_left(ends, now));
    match end {
        End::Past => tracing::error!(%node, "THIS NODE'S CERTIFICATE ENDED {when}: no peer believes what it signs or lets it connect, and it will not start again. {what_to_do}"),
        End::Soon => tracing::error!(%node, "THIS NODE'S CERTIFICATE ENDS {when}, IN {days} DAYS. After that no peer believes it, and it does not start. {what_to_do}"),
        _ => tracing::warn!(%node, "this node's certificate ends {when}, in {days} days. {what_to_do}"),
    }
}

/// Present and publish the later certificate the configuration now gives this node; when it ends. Not while a rotation or a
/// change of roots holds the node's identity: the next round looks again.
pub(crate) fn take_renewed(ctx: &TaskCtx) -> Result<Option<u64>, GossipError> {
    let (Some(tls), Some(cfg)) = (ctx.tls.get(), ctx.config.tls.as_ref()) else { return Ok(None) };
    let Ok(_owner) = ctx.identity_ledger.identity_owner.try_lock() else { return Ok(None) };
    let Some(record) = renewed_record(cfg, &ctx.node_id, tls)? else { return Ok(None) };
    let ends = record_ends_ms(&record);
    tls.activate(tls.renewal_material(record)?)?;
    revocation::publish_own_certificate(ctx, tls);
    #[cfg(feature = "compliance")]
    {
        ctx.audit_history.note_sealed(ctx);
        ctx.audit_history.wake.notify_one();
    }
    Ok(ends)
}
