use crate::error::GossipError;
use crate::signal::reconcile_boundary_from_store;
#[cfg(feature = "tls")] use crate::signal::kv_ns;
use crate::store::intern_key;
use crate::framing::GossipUpdate;
#[cfg_attr(not(feature = "tls"), allow(unused_imports))] // since the caller-context marker moved to `gateway_caller`, used only under `tls`
use bytes::Bytes;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::Ordering,
        Arc,
    },
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    time,
};
use tracing::{info, warn};

use crate::connection::ConnContext;
use super::{GossipAgent, AgentState};
use super::helpers::{kv_delete, kv_scan_prefix, kv_set, kv_subscribe_prefix};
#[cfg(feature = "tls")]
use super::helpers::kv_get;
use super::tasks::{
    ListenerContext, run_gossip_shard, run_health_monitor, run_gc_task, run_listener_task, new_listener,
};

/// **Test-only** hook, per node (`NodeId` as a string), run by graceful shutdown after the gate closes and
/// the departure heartbeat is written, just before the soft-state sweep — so a test can put the outbound
/// path in a given state (a writer evicted, say) for the sweep's frames alone.
#[cfg(test)]
pub(crate) type BeforeSweepHook = std::sync::Arc<dyn Fn(&GossipAgent) + Send + Sync>;
#[cfg(test)]
pub(crate) static TEST_BEFORE_SWEEP: std::sync::LazyLock<papaya::HashMap<String, BeforeSweepHook>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hook, per node, run by `start()` right after it takes the state and before it marks the boundary —
/// where a second, concurrent `start()` lands (#1069's review, finding 3).
#[cfg(test)]
pub(crate) static TEST_AFTER_STATE_TAKEN: std::sync::LazyLock<papaya::HashMap<String, BeforeSweepHook>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// **Test-only** hook, per node, run by `start()` once its prepare has passed and before it checks the state and
/// commits — where a `shutdown()` racing the start lands (#1069's review, finding 6).
#[cfg(test)]
pub(crate) static TEST_BEFORE_COMMIT: std::sync::LazyLock<papaya::HashMap<String, BeforeSweepHook>> =
    std::sync::LazyLock::new(papaya::HashMap::new);

/// What a node keeps in its own directory, `<base_path>/<node>/`, by the directory's name: the KV's log and snapshot, and the journals of
/// `audit`, `declared_authority`, `call_journal`, `grant_journals` and `own_heads`.
const NODE_DIRS: &[&str] = &["kv", "audit", "authority", "calls", "grants", "knowledge"];

/// What [`GossipAgent::start_prepare`] hands [`GossipAgent::start_commit`]: the bound ports, the WAL writer that passed
/// its startup snapshot, the loaded identity and the bulk client — everything that could refuse, resolved.
pub(super) struct Prepared {
    bind_addr:        SocketAddr,
    gossip_listeners: Vec<tokio::net::TcpListener>,
    swim_socket:      Option<(Arc<tokio::net::UdpSocket>, SocketAddr)>,
    #[cfg(feature = "gateway")]
    gateway:          Option<(super::http::PreparedGateway, super::http::BuiltGateway)>,
    wal:              Option<Arc<crate::persistence::WalHandle>>,
    #[cfg(feature = "tls")]
    identity:         Option<PreparedIdentity>,
    #[cfg(all(feature = "gateway", feature = "tls"))]
    bulk_client:      Option<reqwest::Client>,
    /// #995's head journal, opened for the sink drain `start_commit` spawns.
    #[cfg(feature = "compliance")]
    audit_head_journal: Option<super::audit::HeadJournal>,
    #[cfg(feature = "compliance")]
    audit_history: Option<super::audit_history::Opened>,
    /// The audit sink as the prepare read it, once: the drain is spawned for this one only.
    #[cfg(feature = "compliance")]
    audit_sink: Option<Arc<dyn super::audit::AuditSink>>,
    /// What this start did to the KV's files, for the audit: a target and its detail.
    #[cfg(feature = "compliance")]
    kv_to_tell: Option<(String, serde_json::Value)>,
}

/// The TLS identity [`GossipAgent::prepare_identity`] loaded and checked, and the key history it republishes.
#[cfg(feature = "tls")]
pub(super) struct PreparedIdentity {
    tls:     Arc<crate::tls::NodeTls>,
    history: Vec<u8>,
    proof:   Vec<u8>,
}

/// **The start guard (#1069).** Owns what [`GossipAgent::start_prepare`] took that a refusal must give back, and gives
/// it back on every `Err` — by [`Self::undo`], awaited by [`GossipAgent::start`], or, if the start's future is dropped
/// before it returns, by `Drop` — so a `?` anywhere in the prepare cannot skip it:
/// - the agent's state, once this call moved it from `Idle` to `Running` (and only then: a start refused as
///   `AlreadyRunning` leaves the running agent alone), back to `Idle`, with the boundary un-marked;
/// - the WAL writer spawned before the startup snapshot, shut down — which releases the persistence directory's
///   ownership lock — before the state reads `Idle`, so a retry that sees `Idle` finds the directory free;
/// - the journals the prepare opens (grant uses, grant decisions, revocations, client certificates), closed: each
///   holds its file's ownership lock. None is open before a start that took the state, so closing all is exact. A
///   journal file the refused start created stays, empty — nothing is deleted, since the identity journals are shared
///   by every node id on one `base_path` and another agent may own them — and no journal reads an empty file as memory
///   (the grant-decision journal remembers only with an entry, #1069's review round 2).
///
/// Two flags, not one: `released` (what the prepare opened has been closed) and `disarmed` (the start passed). A
/// start's future dropped while [`Self::undo`] awaits still gives the state back on `Drop`.
///
/// The ports, the persistence directory's lock before the writer holds it, and the gateway's listener are locals of
/// the prepare and drop with it. One lock-free struct: `undo` takes no lock (the journals are `ArcSwap`s).
pub(super) struct StartGuard<'a> {
    agent:      &'a GossipAgent,
    owns_state: bool,
    pub(super) wal: Option<Arc<crate::persistence::WalHandle>>,
    released:   bool,
    disarmed:   bool,
}

impl<'a> StartGuard<'a> {
    fn new(agent: &'a GossipAgent) -> Self {
        Self { agent, owns_state: false, wal: None, released: false, disarmed: false }
    }

    /// This call moved the state from `Idle` to `Running`: a refusal from here gives it back.
    fn took_state(&mut self) {
        self.owns_state = true;
    }

    /// The start passed every refusal: nothing is given back.
    fn disarm(mut self) {
        self.disarmed = true;
    }

    /// Close what the prepare opened and un-mark the boundary; returns the WAL writer to stop and the journals closed
    /// (an append the prepare started — the revocation fold journals this node's own anchor — may still hold one). The
    /// state is set by the caller, last.
    fn release_sync(&mut self) -> Released {
        let mut released = Released { wal: None, journals: Vec::new() };
        if self.released || !self.owns_state {
            self.released = true;
            return released;
        }
        let ctx = &self.agent.task_ctx;
        #[cfg(feature = "tls")]
        released.journals.extend([ctx.identity_ledger.close_journal(), ctx.client_certs.close_journal()].into_iter().flatten());
        #[cfg(all(feature = "gateway", feature = "tls"))]
        released.journals.extend([ctx.grant_uses.close_journal(), ctx.grant_decisions_spent.close_journal(), ctx.call_issuer.journal.close()].into_iter().flatten());
        ctx.started.store(false, Ordering::Release);
        released.wal = self.wal.take();
        self.released = true;
        released
    }

    /// Give back everything, awaiting (bounded) the WAL writer's exit and the last handle of each journal closed, so
    /// every ownership lock the start took is free before the state reads `Idle`.
    async fn undo(mut self) {
        let Released { wal, journals } = self.release_sync();
        if !released_within(wal, journals, Vec::new(), "start/refused", Duration::from_secs(5)).await {
            warn!("start: what a refused start opened (its WAL writer, a journal's last append) did not finish within 5 s; its file stays owned until it does");
        }
        self.give_back_state();
    }

    /// `Running` back to `Idle` — once, only if this call took it, and only from `Running`: a `shutdown()` that ran
    /// meanwhile has moved it to `Stopped`, which stays.
    fn give_back_state(&mut self) {
        if std::mem::take(&mut self.owns_state) {
            let _ = self.agent.state.compare_exchange(
                AgentState::Running as u8, AgentState::Idle as u8, Ordering::AcqRel, Ordering::Acquire,
            );
        }
    }
}

/// What [`StartGuard::release_sync`] closed and the caller waits on.
struct Released {
    wal:      Option<Arc<crate::persistence::WalHandle>>,
    #[cfg_attr(not(feature = "tls"), allow(dead_code))]
    journals: Vec<Arc<super::journal::Journal>>,
}

/// Wait — bounded by `bound` on the timer seam, so a recorded run replays it — until `wal`'s writer has exited and each of
/// `journals` has lost its last other handle and has no write at the disk (an append task holds its own until it settles;
/// a journal's lock goes with the last handle and the last write), and each of `closed`, a journal closed under a handle somebody
/// may keep, has written what it was given. `false` when the bound ran out first. Shared by a refused start and `shutdown()`.
pub(super) async fn released_within(
    wal:      Option<Arc<crate::persistence::WalHandle>>,
    journals: Vec<Arc<super::journal::Journal>>,
    closed:   Vec<super::journal::Owned>,
    stream:   &'static str,
    bound:    Duration,
) -> bool {
    let released = async {
        if let Some(wal) = wal {
            wal.shutdown().await;
        }
        for j in journals {
            while Arc::strong_count(&j) > 1 || j.writing() {
                mycelium_core::sim_seam::sleep_ms(stream, 1).await;
            }
        }
        for lock in closed {
            while Arc::strong_count(&lock) > 1 {
                mycelium_core::sim_seam::sleep_ms(stream, 1).await;
            }
        }
    };
    tokio::select! {
        () = released => true,
        () = mycelium_core::sim_seam::sleep_ms(stream, u64::try_from(bound.as_millis()).unwrap_or(u64::MAX)) => false,
    }
}

impl Drop for StartGuard<'_> {
    /// A start whose future was dropped mid-prepare — or mid-`undo`: the same release, without the wait (the WAL
    /// writer exits once its handle is dropped here, and releases the directory when it does), and the state given
    /// back whatever was already released.
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }
        drop(self.release_sync());
        self.give_back_state();
    }
}


impl GossipAgent {
    /// Everything `start()` refuses or warns about before it binds a port or writes its state to disk, in the order
    /// `start()` does it: `validate()`, the tables a build cannot enforce (v2.18.1's class), the OIDC
    /// issuer against the egress list, the credential bindings read into the gate, an audit sink without
    /// `[tls]`, an audit head journal that does not read (#1074), the gateway's exposure (post-360 row P1).
    /// It touches two journals `start()` would refuse: the audit head
    /// journal is only read; `[authority]`'s epochs journal is read and checked for writing (an existing file
    /// opened for append and closed, or a probe file created and removed in the nearest existing directory above a
    /// missing one). One
    /// function so that `mycelium doctor` (docs/plans/adopter-surface.md, X1) says what `start()` would
    /// say, in the same words, by calling it — not by copying it.
    pub(crate) fn preflight(&self) -> Result<(), GossipError> {
        self.config.validate()?;
        // A token table this build cannot enforce fails closed. Named and scoped tokens are
        // honoured only under `compliance` (`gateway_auth`'s `have_scoped`); without it they were
        // parsed, validated and ignored, so a node with no positional token served every gateway
        // route to an anonymous caller — the 2.10.0–2.12.0 open gateway, reached by a build
        // instead of a predicate (doc-coverage run 18, 2026-10-02).
        // A build without the gateway too: its operator believes that somebody is kept out.
        #[cfg(not(feature = "compliance"))]
        for (field, set) in [
            ("gateway_named_tokens", !self.config.gateway_named_tokens.is_empty()),
            ("gateway_scoped_tokens", !self.config.gateway_scoped_tokens.is_empty()),
        ] {
            if set {
                return Err(GossipError::InvalidField {
                    field,
                    reason: "a scoped or named token table is enforced only in a build with the \
                             `compliance` feature; this build would ignore it and run an open \
                             gateway. Build with `--features compliance`, or use \
                             `gateway_auth_token`"
                        .into(),
                });
            }
        }
        // The same class, three more settings (I1 audit of docs/plans/guarantees-and-rule-catalogue.md,
        // 2026-10-02): a table whose enforcing code this build compiled out is refused by name, never
        // accepted and ignored. `[oidc]` was dropped at parse time and left the gateway open; `[tls]`
        // and `[gateway_tls]` were kept and ignored — unauthenticated gossip, bearers in cleartext.
        #[cfg(not(feature = "compliance"))]
        if !self.config.capability_authorities.is_empty() {
            return Err(GossipError::InvalidField {
                field: "capability_authorities",
                reason: "a policy over who may provide a capability is applied only in a build with the `compliance` feature; this \
                         build would admit every provider. Build with `--features compliance`"
                    .into(),
            });
        }
        #[cfg(not(feature = "compliance"))]
        for set in [self.config.oidc.is_some()] {
            if set {
                return Err(GossipError::InvalidField {
                    field: "oidc",
                    reason: "an [oidc] table is enforced only in a build with the `compliance` \
                             feature; this build would ignore it and run an open gateway. Build with \
                             `--features compliance`, or use `gateway_auth_token`"
                        .into(),
                });
            }
        }
        // Every CA certificate and key file the node would read, before it opens a store or binds a port: one a 2.x release
        // made is refused by name, and nothing is written over it.
        #[cfg(feature = "tls")]
        if let Some(tls) = &self.config.tls {
            crate::tls::check_identity_files(tls, &self.node_id)?;
        }
        // `gateway_consent_principals` (identity-and-lifecycle I7, A): the same class twice. A build without the
        // decision routes (`gateway` + `tls`) would accept the table and admit no consent decider; and a build whose
        // gate for the grade's OID is closed (a provisional OID; since the registered PEN 67762 only a test's switch)
        // reads no consent certificate, so it would accept the table and never honour it.
        if !self.config.gateway_consent_principals.is_empty() {
            #[cfg(not(all(feature = "gateway", feature = "tls")))]
            return Err(GossipError::InvalidField {
                field: "gateway_consent_principals",
                reason: "a consent principal's signed decisions are verified only by a build with the `gateway` and `tls` \
                         features; this build would accept the table and admit no consent decider. Build with both, or \
                         remove the table"
                    .into(),
            });
            #[cfg(all(feature = "gateway", feature = "tls"))]
            if !mycelium_core::tls::consent_grade_oid_open() {
                return Err(GossipError::InvalidField {
                    field: "gateway_consent_principals",
                    reason: "consent certificates are not read by this build: its gate for the grade extension's OID \
                             1.3.6.1.4.1.67762.7.1 is closed, as for a provisional OID (identity-and-lifecycle I7), \
                             so this table would be accepted and never honoured. Remove it, or run a build that reads \
                             consent certificates"
                        .into(),
                });
            }
        }
        // `gateway_a2a` in a build without `a2a`: the same class — the switch would be accepted and `/a2a` never served.
        #[cfg(not(feature = "a2a"))]
        if self.config.gateway_a2a {
            return Err(GossipError::InvalidField {
                field: "gateway_a2a",
                reason: "`/a2a` and its card are served only by a build with the `a2a` feature; this build would \
                         accept the switch and serve nothing. Build with `--features a2a`, or remove the setting"
                    .into(),
            });
        }
        // `gateway_a2a_default_skill` in a build without `a2a`: the same class — a default skill for a route never served.
        #[cfg(not(feature = "a2a"))]
        if self.config.gateway_a2a_default_skill.is_some() {
            return Err(GossipError::InvalidField {
                field: "gateway_a2a_default_skill",
                reason: "a default `/a2a` skill is used only by a build with the `a2a` feature; this build would \
                         accept it and serve nothing. Build with `--features a2a`, or remove the setting"
                    .into(),
            });
        }
        // With it: refused by name wherever it would be accepted and do nothing, or would not name a skill — not
        // `"ns/name"` of one key segment each, with no surrounding whitespace (the rule `with_a2a_default_skill` applies,
        // `a2a_default_skill_problem` — not trimmed here, so a TOML value cannot start and then match nothing); `/a2a` not served (neither
        // the switch nor `with_a2a()`); a different default already set in code (one default per node; the code's would
        // silently win). The same default in both is accepted, and so is a retried start, which set it last time.
        #[cfg(feature = "a2a")]
        if let Some(skill) = &self.config.gateway_a2a_default_skill {
            let problem = match skill.split_once('/') {
                None => Some("it is not \"ns/name\""),
                Some((ns, name)) => super::a2a_default_skill_problem(ns, name),
            };
            if let Some(problem) = problem {
                return Err(GossipError::InvalidField {
                    field: "gateway_a2a_default_skill",
                    reason: format!("{skill:?} is not a skill name: {problem}"),
                });
            }
            if !self.task_ctx.a2a_served() {
                return Err(GossipError::InvalidField {
                    field: "gateway_a2a_default_skill",
                    reason: "set, but `/a2a` is not served on this node, so no message would reach it: set \
                             `gateway_a2a = true` (or call `with_a2a()`), or remove the setting"
                        .into(),
                });
            }
            if let Some(code) = self.task_ctx.a2a_default_skill.get()
                && code != skill
            {
                return Err(GossipError::InvalidField {
                    field: "gateway_a2a_default_skill",
                    reason: format!(
                        "names {skill}, but `with_a2a_default_skill` already set {code} in code; a node has one \
                         default skill. Remove one, or make them the same"
                    ),
                });
            }
        }
        // `[authority]` (identity-and-lifecycle I0) in a build that cannot attach what it describes: the same class.
        // Without `compliance` the table would be accepted and every door would enforce nothing.
        #[cfg(not(feature = "compliance"))]
        if self.config.authority.is_some() {
            return Err(GossipError::InvalidField {
                field: "authority",
                reason: "an [authority] table is enforced only in a build with the `compliance` feature (the \
                         evaluator, execution authority, provider enforcement and evidence journal it attaches); \
                         this build would ignore it and every door would enforce nothing. Build with \
                         `--features compliance`, or remove the table"
                    .into(),
            });
        }
        // With it: the declaration is read and this node's authority built and checked here — every refusal by
        // name, before a port is bound — and attached by `start()` (the journal opened there) or by the doctor.
        // One source of authority per node, checked on every call — so a retried `start()` is checked too: any of the
        // three attached in code beside the table is refused, since the code's would be the live one and the table's
        // journal would record nothing (#733's review, finding 1).
        #[cfg(feature = "compliance")]
        if let Some(auth) = &self.config.authority {
            if !self.task_ctx.declared_attached.load(Ordering::Acquire) {
                for (what, attached) in [
                    ("an action evaluator (with_action_evaluator)", self.task_ctx.action_evaluator.get().is_some()),
                    ("an execution authority (with_execution_authority)", self.task_ctx.execution_authority.get().is_some()),
                    ("an evidence journal (with_evidence_journal)", self.task_ctx.evidence_journal.get().is_some()),
                ] {
                    if attached {
                        return Err(GossipError::InvalidField {
                            field: "authority",
                            reason: format!(
                                "{what} is already attached in code; [authority] attaches this node's evaluator, \
                                 execution authority and evidence journal from its declaration, and a node has one \
                                 source of authority. Remove the table, or the attachment"
                            ),
                        });
                    }
                }
            }
            if self.task_ctx.declared_authority.get().is_none() {
                let planned = super::declared_authority::plan(&self.config, &self.node_id, auth)?;
                let _ = self.task_ctx.declared_authority.set(Arc::new(planned));
            }
        }
        // The identity provider is an outbound the substrate chooses (`report.egress`, plan §8): an
        // `[oidc]` table whose issuer or JWKS host a non-empty `egress.allow_hosts` does not permit
        // is a contradiction — the gateway would hold no keys and refuse every token — refused by
        // name here rather than discovered behind a 401.
        #[cfg(feature = "compliance")]
        if let Some(oidc) = &self.config.oidc
            && !self.config.egress.allow_hosts.is_empty()
        {
            for (what, url) in [("issuer", Some(&oidc.issuer)), ("jwks_uri", oidc.jwks_uri.as_ref())] {
                if let Some(url) = url
                    && !self.config.egress.permits_url(url)
                {
                    return Err(GossipError::InvalidField {
                        field: "oidc",
                        reason: format!("egress.allow_hosts does not permit the OIDC {what} `{url}`; the gateway could fetch no keys and would refuse every token — add its host to egress.allow_hosts or remove the [oidc] table"),
                    });
                }
            }
        }
        // Identity-and-lifecycle I5: the node's one OIDC verifier (#759's review, M2) — its gateway validates bearers
        // with it and, when `[oidc]` names an `exchange_audience`, its provider verifies exchanged tokens with it, one
        // JWKS cache and one fetcher between them. A verifying node fetches the keys now, so they are held before the
        // first exchanged token arrives; one that arrives while none is held is refused, retriable (`ot_keys_unavailable`).
        // Built here, fetched in `start()`: `mycelium doctor` runs this on a node it never starts, and fetches nothing
        // (#759's confirm round, N2).
        #[cfg(feature = "compliance")]
        if let Some(oidc) = &self.config.oidc
            && self.task_ctx.oidc_verifier.get().is_none()
        {
            let verifier = Arc::new(super::oidc::OidcVerifier::new(oidc.clone(), self.config.egress.clone()));
            let _ = self.task_ctx.oidc_verifier.set(verifier);
        }
        // I5: a node exchanges an OIDC user's token at the IdP iff `exchange_token_endpoint` is set (the maintainer's
        // decision of 2026-11-11); its audience, client, endpoint and secret are checked here, each refused by name
        // (`oidc_exchange_audience_unset`, `oidc_exchange_client_unset`, `oidc_exchange_endpoint_insecure`,
        // `oidc_exchange_secret_unset`), and the secret read once. No request is made: `mycelium doctor` runs this.
        #[cfg(feature = "compliance")]
        if self.task_ctx.oidc_exchanger.get().is_none()
            && let Some(exchanger) = super::oidc_exchange::OidcExchanger::load(&self.config)?
        {
            let _ = self.task_ctx.oidc_exchanger.set(Arc::new(exchanger));
        }
        // Credential bindings (post-360 plan row L): each value read once, here, into the gate. A value
        // that cannot be read refuses the start by name (never by value); a build without the gate's
        // HTTP client refuses every binding, rather than accept it and attach nothing.
        #[cfg(feature = "gateway")]
        if !self.config.egress_credentials.is_empty() && self.task_ctx.egress_credentials.get().is_none() {
            let gate = super::egress_credentials::EgressCredentials::load(&self.config.egress_credentials, &self.config.egress)?;
            let _ = self.task_ctx.egress_credentials.set(Arc::new(gate));
        }
        // A declared MCP bridge masks its credential's value in every answer it reads; a value under eight bytes would
        // rewrite ordinary text there, so it is refused by name (#905's review, 5). The length only — never the value.
        #[cfg(feature = "gateway")]
        if let Some(gate) = self.task_ctx.egress_credentials.get() {
            for (i, b) in self.config.mcp_bridge.iter().enumerate() {
                if let Some(name) = &b.credential
                    && gate.value_len(name).is_some_and(|n| n < super::mcp_declared::MIN_BRIDGE_CREDENTIAL_BYTES)
                {
                    return Err(GossipError::InvalidField {
                        field: "mcp_bridge",
                        reason: format!(
                            "[{i}] the value of its credential binding is shorter than {} bytes; the bridge masks it in \
                             every answer the server sends, and masking a value that short would rewrite ordinary text — \
                             use a longer credential",
                            super::mcp_declared::MIN_BRIDGE_CREDENTIAL_BYTES
                        ),
                    });
                }
            }
        }
        #[cfg(not(feature = "gateway"))]
        if !self.config.egress_credentials.is_empty() {
            return Err(GossipError::InvalidField {
                field: "egress_credentials",
                reason: "credential bindings are attached by the egress gate, which only a build with the \
                         `gateway` feature has; this build would attach nothing. Build with \
                         `--features gateway`, or remove the bindings"
                    .into(),
            });
        }
        // `[[mcp_bridge]]` in a build without `gateway`: the same class — no HTTP client to bridge with, so the section
        // would be accepted and bridge nothing. Its entries are checked by `validate()` above.
        #[cfg(not(feature = "gateway"))]
        if !self.config.mcp_bridge.is_empty() {
            return Err(GossipError::InvalidField {
                field: "mcp_bridge",
                reason: "a declared MCP bridge is run only by a build with the `gateway` feature (its HTTP client); \
                         this build would accept the section and bridge nothing. Build with `--features gateway`, or \
                         remove the section"
                    .into(),
            });
        }
        // An audit sink on a node with no `[tls]` would receive nothing — records are sealed with
        // the node identity (`audit.chain`), and without it nothing is sealed — a setting accepted
        // and ignored, the class v2.18.1 closed for the token tables (`audit.sink`, plan §8).
        #[cfg(feature = "compliance")]
        if self.task_ctx.audit_sink.get().is_some() && self.config.tls.is_none() {
            return Err(GossipError::InvalidField {
                field: "audit_sink",
                reason: "with_audit_sink needs [tls]: audit records are sealed with the node identity, and \
                         without it nothing is sealed and the sink receives nothing. Configure [tls] or \
                         remove the sink"
                    .into(),
            });
        }
        // #1074: an audit head journal (#995) that does not read refuses here, gated as `start()` reads it — only for a
        // node with a TLS identity (`compliance` implies `tls`, so `[tls]` configured), whatever the sink — so that
        // `mycelium doctor` names it in `start()`'s words. Read-only (`read_journal` opens the file to read and
        // tolerates a torn tail), so a doctor beside a running node is safe; without `[persistence]` there is nothing
        // to read.
        #[cfg(feature = "compliance")]
        if self.config.tls.is_some() {
            super::audit::journaled_head(&self.task_ctx).map_err(super::audit::head_journal_unreadable)?;
        }
        // The directory under `base_path` that bears this node's name is the node's own, and the start closes all that is in it to
        // others. One that holds things and nothing of a node's is somebody else's, named by a wrong `base_path`: refused before it
        // is touched.
        if let Some(p) = &self.config.persistence {
            let own = p.base_path.join(self.node_id.to_string());
            let found = mycelium_core::owner_only::anothers(&own, NODE_DIRS).map_err(|e| GossipError::InvalidField {
                field: "persistence",
                reason: format!("the node's directory {} cannot be read: {e}", own.display()),
            })?;
            if let Some(name) = found {
                return Err(GossipError::InvalidField {
                    field: "persistence",
                    reason: format!(
                        "{} is there, holds `{}` and nothing that a node writes, so it is not this node's directory, and the \
                         node would close everything in it to others. Name another `base_path`, or empty the directory",
                        own.display(),
                        name.to_string_lossy()
                    ),
                });
            }
        }
        // A grant journal of Mycelium 2.x refuses here, before anything is opened or written: what it remembers is never
        // dropped quietly.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        if let Some(p) = &self.config.persistence {
            super::grant_journals::check(&p.base_path, &self.node_id)?;
        }
        // External review R7: a bulk fetch from a TLS gateway verifies it, and is never retried in
        // plaintext — so a gateway on an operator certificate must name the roots its peers'
        // gateways are verified with, and a named file must hold some. Refused by name, here, where
        // `mycelium doctor` runs the same chain.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::bulk::check_bulk_trust(&self.config, &self.node_id)?;
        // A build without `gateway` runs no HTTP server, so a gateway setting would be accepted and
        // ignored — and `http_port` is still advertised as the bulk-transfer port, which nothing
        // serves (realignment repairs R8, found by A2's configuration audit). Refused by name.
        #[cfg(not(feature = "gateway"))]
        for (field, set) in [("http_port", self.config.http_port.is_some()), ("gateway_tls", self.config.gateway_tls.is_some())] {
            if set {
                return Err(GossipError::InvalidField {
                    field,
                    reason: "the HTTP gateway is provided only by a build with the `gateway` feature; \
                             this build would run no gateway and ignore the setting. Build with \
                             `--features gateway`, or remove it"
                        .into(),
                });
            }
        }
        #[cfg(not(feature = "tls"))]
        for (field, set) in [("tls", self.config.tls.is_some()), ("gateway_tls", self.config.gateway_tls.is_some())] {
            if set {
                return Err(GossipError::InvalidField {
                    field,
                    reason: "TLS is provided only by a build with the `tls` feature; this build would \
                             ignore the table and run plaintext — unauthenticated gossip, bearer \
                             tokens in cleartext. Build with `--features tls`"
                        .into(),
                });
            }
        }
        // Plaintext gossip has no identity and no authentication: whoever reaches the port is a member. On one machine
        // that is a development node, and one line says it; beyond it the node is refused by name unless the
        // configuration says it is meant.
        match super::guarantee::mesh_exposure(&self.config) {
            super::guarantee::MeshExposure::Refused(out) => {
                return Err(GossipError::InvalidField {
                    field: "tls",
                    reason: format!(
                        "this node's mesh would reach beyond this host in plaintext ({out}): whoever can reach the \
                         gossip port would be a member, and would read and write what members do. {}, keep \
                         `bind_address` and every bootstrap peer on loopback, or set `allow_plaintext_mesh = true` \
                         (GOSSIP_ALLOW_PLAINTEXT_MESH=1) where the network itself is the boundary",
                        if cfg!(feature = "tls") {
                            "Make a CA with `mycelium tls ca` and a certificate for each node with `mycelium tls issue`, \
                             and name the three files in [tls] (in a container: GOSSIP_TLS_CA_CERT_PEM, \
                             GOSSIP_TLS_CERT_PEM and GOSSIP_TLS_KEY_PEM, and GOSSIP_TLS_AUTO_CERT_DIR for a directory \
                             the node may write to)"
                        } else {
                            "Build with the `tls` feature, which this build lacks, and configure [tls]"
                        },
                    ),
                });
            }
            super::guarantee::MeshExposure::Waived(out) => {
                tracing::warn!(
                    "start: allow_plaintext_mesh is set — gossip is plaintext and unauthenticated beyond this host \
                     ({out}), so whoever can reach the gossip port is a member. Use this only where the network itself \
                     is the boundary; configure [tls] to close it. A node that has [tls] is no member of this mesh: \
                     each closes the other's connections."
                );
            }
            super::guarantee::MeshExposure::Loopback => {
                tracing::info!("start: no [tls] — gossip is plaintext and stays on this host (loopback only)");
            }
            super::guarantee::MeshExposure::Tls => {}
        }
        if let Some(why) = super::guarantee::may_need_memory(&self.task_ctx) {
            tracing::warn!("start: {why}");
        }
        // The node's name: an address of its own, never every interface's.
        let named = self.config.node_id()?;
        if self.node_id != named {
            return Err(GossipError::NodeIdMismatch { node_id: self.node_id.to_string(), bind_addr: named.to_string() });
        }
        // Known by a loopback address, every other machine would dial itself.
        let reaches = |ip: IpAddr| !ip.to_canonical().is_loopback();
        if self.config.advertise_address.is_some() && !reaches(named.to_socket_addr().ip()) {
            let out = if !super::guarantee::binds_loopback_only(&self.config.bind_address) {
                Some(format!("it listens on `{}`", self.config.bind_address))
            } else {
                self.config.bootstrap_peers.iter().find(|p| reaches(p.to_socket_addr().ip())).map(|p| format!("its bootstrap peer `{p}` is there"))
            };
            if let Some(out) = out {
                return Err(GossipError::InvalidField {
                    field: "advertise_address",
                    reason: format!(
                        "the node would be known as `{named}`, a loopback address, to nodes on other hosts ({out}), and each would dial \
                         itself. Set it to the address the others reach this node at"
                    ),
                });
            }
        }
        // The electorate settings bind a build that has consensus; on another they would be read and nothing would vote, lock or elect.
        #[cfg(not(feature = "consensus"))]
        for (field, set) in [("consensus_require_electorate", self.config.consensus_require_electorate), ("consensus_electorate", self.config.consensus_electorate.is_some())] {
            if set {
                return Err(GossipError::InvalidField {
                    field,
                    reason: "it binds locks, elections and consistent writes, which only a build with the `consensus` feature has. \
                             Build with it, or remove the setting: this build proposes nothing, and the secure profiles count `cons.safety_profile` as met by that"
                        .into(),
                });
            }
        }
        // Settings of the provider's enforcement and of call mandates, which a build without `gateway` and `tls` does not have,
        // and mandates, which a node without an identity cannot sign: each would be read and nothing would come of it.
        #[cfg(not(all(feature = "gateway", feature = "tls")))]
        for (field, set) in [("protected_rpc_kinds", !self.config.protected_rpc_kinds.is_empty()), ("gateway_mint_call_mandates", self.config.gateway_mint_call_mandates)] {
            if set {
                return Err(GossipError::InvalidField {
                    field,
                    reason: "a provider's checks and call mandates exist only in a build with the `gateway` and `tls` features; on \
                             this one the work would run unchecked where it is done. Build with both, or remove the setting"
                        .into(),
                });
            }
        }
        if self.config.gateway_mint_call_mandates && self.config.tls.is_none() {
            return Err(GossipError::InvalidField {
                field: "gateway_mint_call_mandates",
                reason: "a call mandate is signed with the node's identity, and this node has no [tls]: no call would carry one, and \
                         none could be cancelled by it. Configure [tls], or remove the setting"
                    .into(),
            });
        }
        // A node whose word others act on after it has restarted must remember what it said.
        if let Some(why) = super::guarantee::needs_memory(&self.task_ctx) {
            return Err(GossipError::InvalidField {
                field: "persistence",
                reason: format!(
                    "this node needs [persistence]: {why}. Give it a directory of its own that outlives a restart: \
                     `[persistence]` with `base_path = \"/var/lib/mycelium\"`"
                ),
            });
        }
        // `/a2a` admits an absent bearer as anonymous and drops a present bearer's scopes, so a
        // configured token does not gate it; only an attached evaluator stands between an anonymous
        // caller and skill dispatch. Said here, at start, so attach order cannot make it spurious.
        // Beyond loopback that is a door for anyone who can reach the port, so it is refused there, and only the open
        // gateway's own waiver lets it through: a token does not close this route.
        #[cfg(feature = "a2a")]
        if self.a2a_dispatch_is_anonymous() {
            if self.config.http_port.is_some()
                && !super::guarantee::binds_loopback_only(&self.config.http_addr)
                && !self.config.gateway_allow_unauthenticated
            {
                return Err(GossipError::InvalidField {
                    field: "gateway_a2a",
                    reason: format!(
                        "/a2a would be served on `{}`, which is not a loopback address, with no action evaluator: an \
                         absent bearer is anonymous there and a present one's scopes are dropped, so a token does not \
                         close it and anyone who can reach the port could run this node's skills. Attach an evaluator \
                         before the start (`[authority]`, or `with_action_evaluator` in code), bind `http_addr` to \
                         loopback, do not serve /a2a, or set `gateway_allow_unauthenticated = true` \
                         (GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED=1) where something in front of the port is the boundary",
                        self.config.http_addr,
                    ),
                });
            }
            tracing::warn!(
                "start: /a2a is mounted with NO action evaluator. A gateway bearer does not gate \
                 this route (an absent bearer is anonymous, a present one's scopes are dropped), \
                 so an ANONYMOUS caller reaches skill dispatch. Attach an evaluator \
                 (`[authority]`, or `with_action_evaluator` in code) or do not expose this node beyond a \
                 trusted network."
            );
        }
        // An open gateway where it is reachable (plan `post-360-hardening.md` row P1). With no credential
        // model every gateway route answers an anonymous caller; on loopback that is a development node,
        // beyond it is anyone who can route to the port. Refused by name unless explicitly waived — and
        // the waiver is said once, here. Without `compliance` the only credential is `gateway_auth_token`
        // (the tables and `[oidc]` were refused above), so the check applies in every gateway build.
        #[cfg(feature = "gateway")]
        match super::guarantee::gateway_exposure(&self.config) {
            super::guarantee::GatewayExposure::Refused => {
                return Err(GossipError::InvalidField {
                    field:  "http_addr",
                    reason: format!(
                        "the gateway would listen on `{}`, which is not a loopback address, with no credential \
                         model — every gateway route would answer anyone who can reach the port. Configure {}, \
                         bind `http_addr` to loopback (`127.0.0.1`), or set `gateway_allow_unauthenticated = true` \
                         (GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED=1) where something in front of the port is the boundary",
                        self.config.http_addr,
                        super::guarantee::GATEWAY_CREDENTIALS,
                    ),
                });
            }
            super::guarantee::GatewayExposure::Waived => {
                tracing::warn!(
                    http_addr = %self.config.http_addr,
                    "start: gateway_allow_unauthenticated is set — the gateway listens on a non-loopback \
                     address with NO credential, so every gateway route answers anyone who can reach the \
                     port. Use this only where the network in front of the port is the boundary; configure \
                     {} to close it.",
                    super::guarantee::GATEWAY_CREDENTIALS,
                );
            }
            _ => {}
        }
        // What is no reason to refuse and is easily not seen: bearers that cross the network in the clear, and credentials on
        // a node that may send them anywhere.
        #[cfg(feature = "gateway")]
        {
            let c = &self.config;
            if c.http_port.is_some() && c.gateway_tls.is_none() && !super::guarantee::binds_loopback_only(&c.http_addr) {
                tracing::warn!(
                    http_addr = %c.http_addr,
                    "start: the gateway answers in plaintext HTTP beyond this host, so a bearer token can be read on the way. \
                     Configure [gateway_tls], or put a proxy that ends TLS in front of it on this host."
                );
            }
            if !c.egress_credentials.is_empty() && c.egress.allow_hosts.is_empty() {
                tracing::warn!(
                    "start: credentials are bound for outbound calls and `egress.allow_hosts` is empty, so this node may reach \
                     any host. Name the hosts it needs."
                );
            }
        }
        // Adopter-surface Y5: a provider checks a protected kind under its own name, so a kind named as one of the
        // operations the exposure policy never holds would be exempt from it at the provider.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        if let Some(k) = self.config.protected_rpc_kinds.iter().find(|k| super::exposure::EXEMPT_OPERATIONS.contains(&k.as_str())) {
            return Err(GossipError::InvalidField {
                field:  "protected_rpc_kinds",
                reason: format!(
                    "`{k}` is an operation the exposure policy never holds (a probe, a compensation, a leave or a grant), \
                     and a provider checks a protected kind under its own name — so work under it would pass every exposure \
                     rule unheld. Name the kind otherwise"
                ),
            });
        }
        // Adopter-surface Y3: a page on another host's origin, reading a gateway that has no credential model.
        // A cross-origin read is made by the operator's browser, so a listed page's script reads whatever the
        // gateway answers anyone — an open loopback gateway included. Only a page on this host may be listed
        // there; anything else needs the bearer to be the boundary.
        #[cfg(feature = "gateway")]
        if !super::guarantee::gateway_credential_model(&self.config)
            && let Some(o) = self.config.gateway_cors_origins.iter().find(|o| !crate::config::cors_origin_is_loopback(o))
        {
            return Err(GossipError::InvalidField {
                field:  "gateway_cors_origins",
                reason: format!(
                    "`{o}` is not a page on this host, and the gateway has no credential model — a script on \
                     that page, run by an operator's browser, would read every listed route the gateway answers \
                     anyone. Configure {}, or list only loopback origins (`http://127.0.0.1:…`, `http://localhost:…`, \
                     `http://[::1]:…`)",
                    super::guarantee::GATEWAY_CREDENTIALS,
                ),
            });
        }
        Ok(())
    }

    /// Plan G5: under a profile, a required guarantee that is not enforced on this node refuses the
    /// start, by name, with what is missing and where to read. `dev` requires nothing. Shared with
    /// `mycelium doctor`, which runs it over a report taken before any start.
    pub(crate) fn profile_check(&self, report: &super::guarantee::GuaranteeReport) -> Result<(), GossipError> {
        let (profile, _) = super::guarantee::selected_profile(&self.config);
        super::guarantee::check(report, profile)
            .map_err(|refusal| GossipError::InvalidField { field: "profile", reason: refusal.to_string() })
    }

    /// Binds the TCP listener(s) and launches background loops.
    ///
    /// **A refused start leaves the agent as it was before the call** (#1069): `Idle`, its boundary unmarked, no WAL
    /// writer running, no journal open and no persistence-directory ownership held, no listener, socket or loop of the
    /// node's — so a retry in the same process behaves like a first start. Every step that can refuse runs in
    /// `start_prepare`, which spawns nothing a refusal would leave behind except what its start guard owns
    /// (the WAL writer, before the startup snapshot); what cannot be undone — the `OnceLock`s that hold the WAL and the
    /// TLS identity, the KV writes, every loop — happens in `start_commit`, which cannot fail. A `shutdown()` that
    /// overtakes the prepare is answered `Shutdown`, and nothing is committed.
    ///
    /// **What outlives a refusal, stated:**
    /// - the host-policy seal (SR3) and, with `gateway` + `tls`, the run-once call-issuer loops (each starts once per
    ///   agent, so a retry starts no second one);
    /// - with `compliance`, `[authority]`'s attachment (its evidence journal, durable epochs, evaluator and execution
    ///   authority, set once in `OnceLock`s): a retry finds it attached and skips it, and neither of its files is read
    ///   as memory of an earlier run the way the grant-decision journal is. `shutdown()` gives both files back;
    /// - the replayed store, in memory (its subscribers notified, the clock advanced past it): a retry replays the same
    ///   files over it, and its startup snapshot persists the result;
    /// - a key and certificate (and, in the development posture, a CA) that `load_or_generate` generated: it runs before
    ///   the startup snapshot, so a refusal there leaves them on disk, and a retry loads them;
    /// - the CA commitment's counters (an untrusted or conflicting operator's file), counted per attempt;
    /// - if the start's future is dropped mid-refusal, or the WAL writer has not exited within 5 s, the state reads
    ///   `Idle` while the writer may still own `wal.bin`: an immediate retry can then be refused for the directory's
    ///   ownership until the writer exits.
    pub async fn start(&self) -> Result<(), GossipError> {
        let mut guard = StartGuard::new(self);
        match self.start_prepare(&mut guard).await {
            Ok(prepared) => {
                #[cfg(test)]
                {
                    let hook = TEST_BEFORE_COMMIT.pin().get(&self.node_id.to_string()).cloned();
                    if let Some(hook) = hook {
                        hook(self);
                    }
                }
                // A `shutdown()` that ran while the prepare awaited has moved the state to `Stopped`: nothing is
                // committed — no loop spawned behind a stopped agent — and what the prepare took is given back. On a
                // multi-thread runtime a shutdown can still land between this check and the (synchronous) commit: at
                // worst the identity records are published after its sweep, and the loops spawned exit at once.
                if self.state.load(Ordering::Acquire) != AgentState::Running as u8 {
                    drop(prepared);
                    guard.undo().await;
                    return Err(GossipError::Shutdown);
                }
                guard.disarm();
                self.start_commit(prepared);
                Ok(())
            }
            Err(e) => {
                guard.undo().await;
                Err(e)
            }
        }
    }

    /// Every step of [`Self::start`] that can refuse, in order (#1069): nothing in here may leave behind anything the
    /// `guard` does not own and undo. Returns what [`Self::start_commit`] needs.
    async fn start_prepare(&self, guard: &mut StartGuard<'_>) -> Result<Prepared, GossipError> {
        self.preflight()?;
        #[cfg(feature = "gateway")]
        if let Some(why) = super::gateway_caller::issuer_of_another_node(&self.config, &self.node_id) {
            tracing::warn!("start: {why}");
        }
        // The bind address, checked with the rest of the configuration — before the state or the boundary is touched (#1069's
        // review, finding 5). The node id was checked in `preflight()`.
        let bind_ip: IpAddr = self.config.bind_address.parse().map_err(|e| {
            GossipError::InvalidField {
                field:  "bind_address",
                reason: format!("'{}': {}", self.config.bind_address, e),
            }
        })?;
        let bind_addr = SocketAddr::new(bind_ip, self.config.bind_port);
        // I5: a verifying node fetches its IdP's keys now, so they are held before the first exchanged token arrives —
        // here, not in `preflight()`, which `mycelium doctor` runs without starting the node (#759's confirm round, N2).
        #[cfg(feature = "compliance")]
        if let Some(v) = self.task_ctx.oidc_verifier.get()
            && v.config().exchange_audience.is_some()
        {
            v.warm();
        }
        // `gateway_a2a`: the card and `/a2a`, mounted as `with_a2a()` mounts them — before the boundary, so the
        // routes are merged into the gateway this start builds. Once: beside `with_a2a()`, or on a retried start,
        // nothing more is mounted. The warning and the report have already read the switch (`a2a_served`).
        #[cfg(feature = "a2a")]
        if self.config.gateway_a2a {
            self.mount_a2a();
        }
        // `gateway_a2a_default_skill`, checked by `preflight()`: equal to any default set in code, so this sets it or
        // finds it set.
        #[cfg(feature = "a2a")]
        if let Some(skill) = &self.config.gateway_a2a_default_skill {
            let _ = self.task_ctx.a2a_default_skill.set(skill.clone());
        }
        // The gateway's router, assembled before anything is started (#1038's review, round 3, finding 1): two
        // routers registering one path and method refuse the start here, with no listener bound, no loop running
        // and the boundary not passed. The routes stay registered (cloned, not taken), so a later start sees them
        // again; they are taken when the gateway is served below. Under `panic = "abort"` the conflict aborts the
        // process here instead, still before any of that.
        #[cfg(feature = "gateway")]
        let built_gateway = match self.config.http_port {
            None => None,
            Some(_) => {
                let extra = self.extra_routes.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match super::http::build_gateway(Arc::clone(&self.task_ctx), self.shutdown_tx.subscribe(), extra) {
                    Ok(built) => Some(built),
                    Err(e) => return Err(GossipError::InvalidField {
                        field:  "gateway",
                        reason: format!("the gateway's router cannot be assembled: {e}"),
                    }),
                }
            }
        };
        // Identity-and-lifecycle I4, PR 2: a minting gateway re-asserts the `call:` checkpoints it issued when another
        // value lands at their keys; a node with `collect_expired_records` collects the `call/` and `grant/` records
        // past D-5's floor.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        if self.config.gateway_mint_call_mandates {
            super::call_issuer::start_reassertion(&self.task_ctx);
        }
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let _ = super::call_issuer::start_collector(&self.task_ctx);
        // `[authority]`'s plan, attached before the boundary: the journal opened first (identity-and-lifecycle I0).
        #[cfg(feature = "compliance")]
        if let Some(planned) = self.task_ctx.declared_authority.get().cloned()
            && !self.task_ctx.declared_attached.load(Ordering::Acquire)
        {
            super::declared_authority::attach(self, &planned)?;
        }
        // The state, taken before the boundary is marked (#1069's review, finding 3): a start that loses this race is
        // refused here and never touches `started`, so it cannot un-mark the boundary of the start that won.
        match self.state.compare_exchange(
            AgentState::Idle as u8, AgentState::Running as u8,
            Ordering::AcqRel, Ordering::Acquire,
        ) {
            // From here this call owns the transition, and its guard undoes it on any refusal (#1069).
            Ok(_) => guard.took_state(),
            Err(v) if v == AgentState::Running as u8 => {
                return Err(GossipError::AlreadyRunning);
            }
            Err(_) => {
                return Err(GossipError::Shutdown);
            }
        }
        #[cfg(test)]
        {
            let hook = TEST_AFTER_STATE_TAKEN.pin().get(&self.node_id.to_string()).cloned();
            if let Some(hook) = hook {
                hook(self);
            }
        }
        // The lifecycle boundary (plan G13): every attachment is in and the configuration is what it
        // is. Resolve every registered guarantee against this node and say so, once, before traffic.
        self.task_ctx.started.store(true, std::sync::atomic::Ordering::Release);
        // SR3: seal the host-policy slot before the report reads it — an `attach_host_policy` racing this boundary
        // then fails (and is counted) instead of landing after the report was computed without it. A start refused
        // below keeps the seal: its report was computed, so a later attachment is late too.
        super::host_policy::seal(&self.task_ctx);
        // Identity-and-lifecycle I7-S, PR 2: the start fence's origin — a node that cannot remember what an earlier
        // process answered refuses the signed issues that process could have admitted. Marked on every start (a memory
        // never marked fences every signed issue: fail closed); the replay corpus records this clock read.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        {
            let (behind, ahead) = super::gateway_caller::client_issue_time_window(&self.task_ctx);
            // By what this node decides ends by, the later of its readings: then the more is fenced.
            self.task_ctx.grant_decisions_spent.mark_started(self.task_ctx.hlc.decision_now_ms(), behind.saturating_add(ahead).saturating_add(1));
        }
        let report = super::guarantee::report(&self.task_ctx);
        super::guarantee::log_report(&report);
        if let Some(why) = super::gateway_caller::no_gateways_named(&self.task_ctx) {
            tracing::warn!("start: {why}");
        }
        // Plan G5 (`profile_check`, shared with `mycelium doctor`): a refusal here un-marks the boundary — the guard's,
        // since this call holds the state.
        self.profile_check(&report)?;
        // The persistence directory and its ownership (realignment repairs R2: one agent per persistence directory),
        // first: a second agent on one directory would replay, snapshot and append to the same `wal.bin`, and is refused
        // for that by name — never for a port it shares with the first (#1062 moved the binds below ahead of the
        // replay). Nothing is spawned yet, so a refusal here leaves the agent startable again.
        let persistence_owned = match self.config.persistence {
            Some(ref pcfg) => {
                let dir = pcfg.base_path.join(self.node_id.to_string()).join("kv");
                // Every directory on the way to `kv/` has its entry synced in the one above it, on every
                // start (external review 2026-10-31 F7, plan row R6; #718's review); `wal.bin`'s own
                // entry in `kv/` is synced by the start-time snapshot below, which renames into `kv/` and
                // syncs it before the first append.
                let created = {
                    let dir = dir.clone();
                    tokio::task::spawn_blocking(move || {
                        // The node's own directory, which bears its name, and what an earlier release left open to others there.
                        let own = dir.parent().unwrap_or(&dir);
                        if !own.try_exists()? {
                            if let Some(base) = own.parent().filter(|b| !b.as_os_str().is_empty()) {
                                mycelium_core::persistence::create_dir_all_synced(base)?;
                            }
                            mycelium_core::owner_only::create_own_dir(own)?;
                            mycelium_core::persistence::sync_parent_dir(own)?;
                        }
                        mycelium_core::owner_only::close_all(own);
                        mycelium_core::persistence::create_dir_all_synced(&dir)
                    })
                        .await
                        .unwrap_or_else(|e| Err(std::io::Error::other(format!("the directory task failed: {e}"))))
                };
                if let Err(e) = created {
                    // A refusal, not a warning (realignment repairs R7). This used to log and start the
                    // node **in memory**, so every write was lost on the next restart while the
                    // guarantee report — resolved from the configuration alone — still said
                    // `persist.configured: enforced`, and `secure-single-domain` let it start.
                    return Err(GossipError::InvalidField {
                        field: "persistence",
                        reason: format!("the persistence directory {} could not be prepared — a directory on its path could not be created, or its entry could not be synced: {e}; a node configured to persist does not start without it", dir.display()),
                    });
                }
                // A second would replay, snapshot and append to the same `wal.bin`; it used to get
                // as far as the bind and fail for the port, with the shared WAL never named.
                match crate::persistence::OwnershipLock::acquire(&dir.join("wal.bin")) {
                    Ok(lock) => Some((dir, lock)),
                    Err(e) => {
                        return Err(GossipError::InvalidField {
                            field: "persistence",
                            reason: format!("{e}; one agent per persistence directory"),
                        });
                    }
                }
            }
            None => None,
        };
        // #1062: every port this start binds — the gossip listener's, the SWIM socket's, the gateway's (with its TLS
        // material) — is bound here, before the store is replayed, the identity loaded or any loop spawned. A refusal
        // returns with no listener, socket or loop of the node's held, and the guard gives back the state and the boundary
        // (#1069). The bind used to come after the WAL writer, the identity watcher, the gossip listener
        // and four loops: a busy port left them running, the WAL's ownership held (a retry blamed "another" owner),
        // and a second `start()` could panic ("gossip loop started twice"). The TCP ports listen from here — on Linux a
        // bound socket that does not listen does not hold its port against another `SO_REUSEADDR` bind — so a
        // connection made during replay queues in the backlog until the accept loops are spawned below.
        let gossip_listeners = self.bind_gossip_listeners(bind_addr).await?;
        #[cfg(feature = "gateway")]
        let mut gateway = match (self.config.http_port, built_gateway) {
            (Some(port), Some(built)) => Some((self.bind_gateway(port)?, built)),
            _ => None,
        };
        let swim_socket = if self.config.swim_failure_detector {
            Some(self.bind_swim_socket(bind_addr).await?)
        } else {
            None
        };
        // Replay WAL + snapshot before any boundary/quorum warm-up reads the store.
        // What the audit is to say of it, once it can: a tail that was cut, or files set aside.
        #[cfg(feature = "compliance")]
        let mut kv_to_tell: Option<(String, serde_json::Value)> = None;
        let withheld = |dir: &std::path::Path, e: std::io::Error, what: &str| GossipError::InvalidField {
            field: "persistence",
            reason: format!("{what} {}: {e}; whether this node may vote cannot be told, so it does not start", dir.join(crate::persistence::VOTES_WITHHELD).display()),
        };
        let mut wal_dir: Option<(std::path::PathBuf, crate::persistence::OwnershipLock)> = None;
        // Why the files there are to be set aside (`quarantine`), once nothing but the first snapshot can refuse the start.
        let mut unreadable: Option<String> = None;
        if let (Some(pcfg), Some((dir, ownership))) = (self.config.persistence.as_ref(), persistence_owned) {
            let kv_state     = Arc::clone(&self.kv_state);
            let intern_keys  = self.config.intern_keys;
            let intern_max   = self.config.intern_max_keys;

            // What the files hold from a clock that ran ahead ([`FromAhead`]) is applied after the rest. The time is that of this agent's making: no
            // further look at the clock, which a recording would have to hold.
            let mut ahead = FromAhead::new(self.task_ctx.hlc.refuses_past(mycelium_core::hlc::physical_ms(self.task_ctx.hlc.current()))); // C11: made from the wall clock just now, and nothing has moved it
            let apply_fn = {
                let kv_state = Arc::clone(&kv_state);
                let ahead = &mut ahead;
                move |entry: crate::framing::SyncEntry| {
                    let Some(entry) = ahead.keep(entry) else { return };
                    let key = if intern_keys {
                        intern_key(entry.key, intern_max)
                    } else {
                        entry.key
                    };
                    let upd = GossipUpdate {
                        nonce:        crate::framing::ANTI_ENTROPY_NONCE,
                        sender:       0,
                        ttl:          1,
                        is_tombstone: entry.is_tombstone,
                        timestamp:    entry.timestamp,
                        key,
                        value:        entry.value,
                    };
                    // Replay applies no cap (ER43's review round 2, N1): it restores what the store applied before the
                    // crash, whatever the WAL's order; refused records were never appended.
                    let _ = crate::store::apply_and_notify_uncapped(&kv_state, &upd);
                }
            };

            let cipher = self.data_at_rest_cipher.get().cloned();

            // A start before this one set files aside: the node has voted since as nobody, and goes on so.
            if let Some(why) = crate::persistence::votes_withheld(&dir).map_err(|e| withheld(&dir, e, "cannot read"))? {
                self.withhold_votes(why);
                let aside = crate::persistence::files_set_aside(&dir);
                if !aside.is_empty() {
                    warn!("persistence: {} holds files that an earlier start set aside: {}. What was in them and is at no peer is not in this node's store", dir.display(), aside.join(", "));
                }
            }

            // The ownership lock taken above is held from here by the WAL writer.
            match crate::persistence::replay(&dir, cipher.as_ref(), apply_fn).await {
                Ok(read) => {
                    if read.max_ts > 0 { self.task_ctx.hlc.observe(ahead.newest); }
                    ahead.date_again(&self.task_ctx, intern_keys, intern_max);
                    #[cfg(feature = "compliance")]
                    if let Some(t) = read.torn {
                        kv_to_tell = Some((format!("{}kv/wal", super::audit::JOURNAL_CUT_TARGET), serde_json::json!({ "records_kept": t.entries, "at_byte": t.at, "bytes_cut": t.bytes, "whole_entries_cut": t.gone })));
                    }
                }
                // A file of another release is no unreadable state: it is whole, and no setting starts a node over it.
                Err(e) if crate::persistence::of_another_release(&e) => {
                    return Err(GossipError::InvalidField { field: "persistence", reason: e.to_string() });
                }
                // Unreadable persisted state (`persist.replay`, plan §8): refuse by default — a
                // node that starts over state it could not read would snapshot over it. Under
                // `quarantine` the files are moved aside, never deleted, and the node starts from what was readable.
                Err(e) => match pcfg.on_unreadable {
                    crate::config::OnUnreadable::Refuse => {
                        return Err(GossipError::InvalidField {
                            field: "persistence",
                            reason: format!("{e}; set `persistence.on_unreadable = \"quarantine\"` to move the files aside (they are never deleted) and start from what could be read of them; the node then takes part in no vote under its name, for good, since what it promised and accepted is in those files (to have a voter again, retire it and take in a new node). Do so on one node at a time and while a peer that has the KV runs: if none does, keep every node's files and see docs/operations/deployment.md, \"Every node refuses its files\""),
                        });
                    }
                    crate::config::OnUnreadable::Quarantine => {
                        // What the node wrote before the damage is not newer than what it writes next, its clock set back or not.
                        self.task_ctx.hlc.observe(ahead.newest);
                        // Nothing is moved yet: a start that is refused further on leaves the directory as it found it. But this process votes no more from here on.
                        let _ = self.task_ctx.votes_withheld.set(e.to_string());
                        ahead.date_again(&self.task_ctx, intern_keys, intern_max);
                        unreadable = Some(e.to_string());
                    }
                },
            }

            // F1 (ER11): this node's own opacity marks state what the previous process observed; clear them, and
            // let their owners derive them again. Before the startup snapshot below, which persists the clearing.
            let cleared = super::opacity::clear_own_replayed_marks(&self.task_ctx.core, &self.node_id);
            if cleared > 0 {
                tracing::info!(cleared, "persistence: cleared this node's replayed opacity marks; their owners derive them again");
            }

            // Critique plan row CR2: this node's own grant uses, read back before any door admits a call —
            // a use made before the restart reads used whatever the gossip KV now holds at its marker. A journal
            // opened here is closed by the guard if the start is refused below (#1069): it holds its file's lock.
            #[cfg(all(feature = "gateway", feature = "tls"))]
            {
                let path = super::grant_journals::uses_path(&pcfg.base_path, &self.node_id);
                // First how late it was when this node went down, as its journals say: a clock set back since brings nothing back that had
                // ended by then, and what they hold is read by that.
                let (base, node) = (&pcfg.base_path, &self.node_id);
                let journals = [path.clone(), super::grant_journals::decisions_path(base, node), super::call_journal::path(base, node)];
                self.task_ctx.hlc.decides().was(journals.iter().flat_map(|journal| super::grant_journals::readings(journal)));
                if let Err(e) = self.task_ctx.grant_uses.open_journal(&path, self.task_ctx.hlc.moment().forget_ms) {
                    return Err(GossipError::InvalidField {
                        field: "persistence",
                        reason: format!("the grant-use journal {} cannot be opened: {e}", path.display()),
                    });
                }
                // Identity-and-lifecycle I7-S, PR 2: the answers this node gave to grant requests, read back before
                // any decision route serves — a request it answered before the restart stays answered whatever the
                // gossip KV now holds at its answer's key.
                let path = super::grant_journals::decisions_path(&pcfg.base_path, &self.node_id);
                if let Err(e) = self.task_ctx.grant_decisions_spent.open_journal(&path, self.task_ctx.hlc.moment().forget_ms) {
                    return Err(GossipError::InvalidField {
                        field: "persistence",
                        reason: format!("the grant-decision journal {} cannot be opened: {e}", path.display()),
                    });
                }
                // The calls this gateway issued before the restart, held again before a door serves, so that they can be
                // cancelled. A file that does not read never refuses the start.
                if self.config.gateway_mint_call_mandates {
                    super::call_issuer::restore(&self.task_ctx, &super::call_journal::path(&pcfg.base_path, &self.node_id));
                }
            }
            wal_dir = Some((dir, ownership));
        }

        // The TLS identity's refusals (#1069), before the WAL writer is spawned and before anything is installed or
        // written: the identity loaded, its journals opened, a revoked own key and the CA commitment refused here. It
        // is installed — published, set, watched — by `start_commit`.
        #[cfg(feature = "tls")]
        let identity = match self.config.tls {
            Some(ref tls_cfg) => Some(self.prepare_identity(tls_cfg)?),
            None => None,
        };
        // The bulk https client (R7), built over the identity just loaded: on the node-cert path it verifies a peer's
        // gateway with the fleet's own client configuration. Installed by `start_commit`.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        let bulk_client = super::bulk::prepare_bulk_trust(&self.config, &self.task_ctx.bulk_transport, identity.as_ref().map(|i| &*i.tls))?;
        // A gateway that reuses the node's identity certificate takes it up now that it is loaded (#1062).
        #[cfg(feature = "gateway")]
        if let Some((prepared, _)) = gateway.as_mut() {
            #[cfg(feature = "tls")]
            let ready = prepared.ready(identity.as_ref().map(|i| &*i.tls));
            #[cfg(not(feature = "tls"))]
            let ready = prepared.ready();
            ready.map_err(|e| GossipError::InvalidField { field: "gateway", reason: format!("the gateway cannot come up: {e}") })?;
        }

        // #995 (#1073's review, findings 1–3): the node-local head journal — what this node offered to the sink — is read
        // first and resumed past, so no seq it offered is signed again whatever the store kept. An unreadable journal
        // refuses the start: the head would be a guess. `preflight()` raises that refusal first (#1074, so the doctor
        // sees it); this read is for the value, and maps a failure here — a journal changed since — the same way. The drain writes it only with a sink and `[persistence]`. Here,
        // with the other refusals (#1069): a journal opened and then refused below (the startup snapshot) is dropped with
        // the prepare, and its lock with it; nothing is deleted. The journal is read only for a node with a TLS identity,
        // as before (`restore_chain_head`, in `start_commit`, needs it installed).
        // The sink, read once (#1082's review): the drain `start_commit` spawns is for this sink, the one the head journal
        // below is opened for. A sink attached from another task after this read — during the startup snapshot, say —
        // gets no drain, as a sink attached after `start()` does (`audit.sink`), and never a drain without its journal.
        #[cfg(feature = "compliance")]
        let audit_sink = self.task_ctx.audit_sink.get().cloned();
        #[cfg(feature = "compliance")]
        let audit_head_journal: Option<super::audit::HeadJournal> = match identity {
            Some(_) => {
                let journaled = super::audit::journaled_head(&self.task_ctx).map_err(super::audit::head_journal_unreadable)?;
                match (&self.config.persistence, &audit_sink) {
                    (Some(p), Some(_)) => {
                        let path = super::audit::head_journal_path(p, &self.node_id);
                        Some(super::audit::HeadJournal::open(&path, journaled).map_err(|e| GossipError::InvalidField {
                            field: "persistence",
                            reason: format!("the audit head journal {} cannot be opened: {e}", path.display()),
                        })?)
                    }
                    _ => None,
                }
            }
            None => None,
        };

        // What this node saw of every audit stream, and the checkpoints it made (`audit_history`), in a journal of its own.
        #[cfg(feature = "compliance")]
        let audit_history: Option<super::audit_history::Opened> = match (&self.config.persistence, &identity) {
            (Some(p), Some(_)) => Some(super::audit_history::AuditHistory::open(&super::audit_history::AuditHistory::path(p, &self.node_id)).map_err(|e| {
                GossipError::InvalidField { field: "persistence", reason: format!("the audit history journal cannot be read: {e}") }
            })?),
            _ => None,
        };

        // The WAL writer, last: its startup snapshot is the one refusal that needs it running. The guard owns it until
        // `start_commit` installs it, and shuts it down — releasing the directory's ownership — if the snapshot refuses.
        let wal = match (self.config.persistence.as_ref(), wal_dir) {
            (Some(pcfg), Some((dir, ownership))) => {
                let kv_dir = dir.clone();
                if let Some(why) = &unreadable {
                    // First the mark, then the move: a crash in between leaves a node that does not vote, never one that forgot and does.
                    crate::persistence::withhold_votes(&dir, why).map_err(|e| withheld(&dir, e, "cannot write"))?;
                    self.withhold_votes(why.clone());
                    let moved = crate::persistence::quarantine_unreadable(&dir).map_err(|e| GossipError::InvalidField {
                        field: "persistence",
                        reason: format!("the files that cannot be read could not be set aside: {e}; the node does not start, or its next snapshot would be written over them. Those that were moved before are back in their place, unless this says otherwise. It is marked as one that takes part in no vote any more"),
                    })?;
                    warn!("persistence: {why}; quarantined {moved:?} — starting from what was readable; the fleet re-fills the rest by anti-entropy");
                    #[cfg(feature = "compliance")]
                    {
                        kv_to_tell = Some((super::audit::KV_SET_ASIDE_TARGET.to_string(), serde_json::json!({ "why": why, "files": moved })));
                    }
                }
                let kv_state = Arc::clone(&self.kv_state);
                let node_id  = self.node_id.clone();
                // Inject the Layer-II opacity check the snapshot loop uses to defer
                // (core takes only the closure; it stays unaware of `sys/load/`).
                let defer_snapshot: Option<crate::persistence::SnapshotDeferHook> = {
                    let kv2 = Arc::clone(&kv_state);
                    let nid2 = node_id.clone();
                    // Any self-opacity defers; the snapshot's own mark only within the fleet's
                    // freshness bound, so a stale one cannot defer for ever.
                    let max_age_ms = super::opacity::opaque_freshness_ms(&self.config);
                    Some(Arc::new(move || super::opacity::defer_snapshot_on_self_opacity(&kv2, &nid2, max_age_ms)))
                };
                let handle = crate::persistence::spawn_wal_writer(
                    dir,
                    pcfg.sync_mode,
                    pcfg.snapshot_wal_threshold,
                    pcfg.snapshot_interval_secs,
                    kv_state,
                    node_id,
                    Arc::clone(&self.task_ctx.hlc),
                    self.config.default_ttl,
                    self.data_at_rest_cipher.get().cloned(),
                    defer_snapshot,
                )
                .with_ack_timeout_ms(self.config.wal_ack_timeout_ms);
                let handle = Arc::new(handle);
                handle.hold_ownership(ownership);
                guard.wal = Some(Arc::clone(&handle));
                // The snapshot that repairs a torn WAL tail (`do_snapshot` step 4 truncates the
                // file) and bounds the next restart's replay window. Its result used to be
                // discarded, which started the node behind the torn frame it could not remove and
                // let the next appends be acknowledged there (realignment repairs R2; the review's
                // F01). A refusal by default — a node used to start degraded — or, under
                // `quarantine`, a warning: the files are readable, so nothing is moved aside.
                if let Err(e) = handle.trigger_snapshot().await {
                    // What was dated again is on the disk under its old stamps only, until a snapshot is: the next start would date it after what is written from here on.
                    // Not where this start set the files aside: nothing reads them again, and a refusal would leave the next start with nothing.
                    let dated_again = unreadable.is_none() && self.task_ctx.transport_bounds.kv_dated_again.load(std::sync::atomic::Ordering::Relaxed) > 0;
                    match if dated_again { crate::config::OnUnreadable::Refuse } else { pcfg.on_unreadable } {
                        crate::config::OnUnreadable::Refuse if dated_again => {
                            return Err(GossipError::InvalidField {
                                field: "persistence",
                                reason: format!("the first snapshot of this start cannot be written: {e}. This node's files hold entries from a clock that ran ahead, which were dated again, and the disk has to take a snapshot of them before the node writes anything: make room or fix the directory, then start it again. No setting starts it without"),
                            });
                        }
                        crate::config::OnUnreadable::Refuse => {
                            return Err(GossipError::InvalidField {
                                field: "persistence",
                                reason: format!("the startup snapshot that repairs the WAL failed: {e}; the node would otherwise append behind a tail it cannot remove — fix the directory, or set `persistence.on_unreadable = \"quarantine\"` to start without the repair; the node then takes part in no vote under its name, for good"),
                            });
                        }
                        crate::config::OnUnreadable::Quarantine => {
                            // What this node votes now may not survive a restart, so it votes no more.
                            let why = format!("the startup snapshot that repairs the log failed: {e}");
                            // Where files were set aside the mark is there already, and a refusal now would leave the next start with nothing of them.
                            if unreadable.is_none() {
                                crate::persistence::withhold_votes(&kv_dir, &why).map_err(|e| GossipError::InvalidField {
                                    field: "persistence",
                                    reason: format!("{why}, and the mark that it votes no more cannot be written: {e}"),
                                })?;
                                self.withhold_votes(why);
                            }
                            warn!("persistence: the startup snapshot that repairs the WAL failed: {e}; starting without the repair under `on_unreadable = \"quarantine\"` — appends before the next successful snapshot may not survive a restart");
                        }
                    }
                }
                Some(handle)
            }
            _ => None,
        };

        Ok(Prepared {
            bind_addr,
            gossip_listeners,
            swim_socket,
            #[cfg(feature = "gateway")]
            gateway,
            wal,
            #[cfg(feature = "tls")]
            identity,
            #[cfg(all(feature = "gateway", feature = "tls"))]
            bulk_client,
            #[cfg(feature = "compliance")]
            audit_head_journal,
            #[cfg(feature = "compliance")]
            audit_history,
            #[cfg(feature = "compliance")]
            audit_sink,
            #[cfg(feature = "compliance")]
            kv_to_tell,
        })
    }

    /// The TLS identity's fallible steps (#1069), in [`Self::start_prepare`]: load it, compute the history it
    /// republishes, open its journals, refuse a key its own records show revoked and pin the CA commitment. Nothing
    /// is published or installed here; a journal opened is closed by the start guard on a refusal.
    #[cfg(feature = "tls")]
    fn prepare_identity(&self, tls_cfg: &mycelium_core::config::TlsConfig) -> Result<PreparedIdentity, GossipError> {
        let arc_tls = Arc::new(crate::tls::load_or_generate(tls_cfg, &self.node_id, std::sync::Arc::clone(&self.task_ctx.removed), std::sync::Arc::clone(&self.task_ctx.key_standing))?);
        // Publish Ed25519 verifying key so peers can verify signed consensus
        // messages. Preserve the FULL key history from any persisted
        // `sys/identity/{self}` entry (WS5 multi-key archival) — `current`
        // first, then every prior key — so records signed by an earlier key
        // still verify after a restart, across any number of rotations.
        let vk = arc_tls.verifying_key_bytes();
        // Post-360 plan row Q (the confirming review's N2): the history this node
        // republishes comes from what it can show it held — its certificate records and its
        // own verified sealed record — never the raw `sys/identity/{self}` value, which any
        // member can write.
        let existing = super::revocation::own_history_at_start(&self.task_ctx, &arc_tls);
        let history = super::helpers::encode_identity_history(vk, &existing);
        // identity-auth Phase 2: a proof signed by the current key, so peers can
        // authenticate the history against the CA anchor / a trusted key.
        let proof = super::helpers::sign_identity_proof(&arc_tls, &history);
        // Post-360 plan row Q: the journal of counted revocations, read before anything is
        // judged, so a revocation hidden while this node was down still counts.
        if let Some(p) = &self.config.persistence {
            let path = p.base_path.join("identity").join("revocations.journal");
            if let Err(e) = self.task_ctx.identity_ledger.open_journal(&path) {
                return Err(crate::error::GossipError::InvalidField {
                    field: "persistence",
                    reason: format!("the revocation journal {} cannot be opened: {e}", path.display()),
                });
            }
            // Identity-and-lifecycle I1: the client principals' supersession marks, read before any
            // client key is judged, so a key superseded while this node was down stays refused.
            let path = p.base_path.join("identity").join("client-certs.journal");
            if let Err(e) = self.task_ctx.client_certs.open_journal(&path) {
                return Err(crate::error::GossipError::InvalidField {
                    field: "persistence",
                    reason: format!("the client-certificate journal {} cannot be opened: {e}", path.display()),
                });
            }
        }
        // A node starting with a key its own records show revoked — a key file restored
        // from a backup, or `key_pem` reloading a key a rotation retired — would re-issue a
        // certificate for it. Refuse, loudly: the node has restored a revoked key.
        if let Some(end) = super::revocation::own_key_ended(&self.task_ctx, &arc_tls) {
            let how = if end.stolen.is_some() { "called stolen" } else { "retired, because a newer key replaced it" };
            let reason = format!(
                "this node's own records say the key it is starting with was {how}: it is a key restored from a backup, \
                 `key_pem` still names the old one, or the fleet's CA revoked it. No other node accepts it any more. Start with the current key, or issue a \
                 new one (`mycelium tls issue --node {}`)",
                self.node_id
            );
            tracing::error!(node = %self.node_id, "refusing to start: {reason}");
            return Err(crate::error::GossipError::InvalidField { field: "tls", reason });
        }
        // Identity-and-lifecycle I2 (PR 2b): the CA's commitment to its successor — pinned from the
        // operator's file only, persisted, refused without `[persistence]`, a second one refused.
        super::ca_commit::at_start(&self.task_ctx, tls_cfg, &arc_tls)?;
        Ok(PreparedIdentity { tls: arc_tls, history, proof })
    }

    /// Everything [`Self::start`] does once [`Self::start_prepare`] has passed: it cannot fail, so nothing it does is
    /// ever left behind by a refusal (#1069) — the WAL and the TLS identity installed, the identity published and
    /// watched, every loop spawned.
    fn start_commit(&self, prepared: Prepared) {
        let Prepared {
            bind_addr,
            gossip_listeners,
            swim_socket,
            #[cfg(feature = "gateway")]
            gateway,
            wal,
            #[cfg(feature = "tls")]
            identity,
            #[cfg(all(feature = "gateway", feature = "tls"))]
            bulk_client,
            #[cfg(feature = "compliance")]
            mut audit_head_journal,
            #[cfg(feature = "compliance")]
            audit_history,
            #[cfg(feature = "compliance")]
            audit_sink,
            #[cfg(feature = "compliance")]
            kv_to_tell,
        } = prepared;
        // Before any listener runs, and at each start: a call for the last process is not this one's.
        self.task_ctx.names.draw(self.task_ctx.hlc.decision_now_ms());
        if let Some(handle) = wal {
            let _ = self.task_ctx.wal.set(handle);
        }

        self.rehydrate_boundary_from_kv();
        self.warm_quorum_from_layer1();
        // Recover the acceptor's memory **before** any listener can vote. Without this a node that
        // restarts mid-ballot forgets what it accepted and can vote again, for a different value,
        // at the same ballot — the one-vote-per-ballot guarantee would hold only for a process
        // lifetime. See `consensus::prewarm_accepted`.
        #[cfg(feature = "consensus")]
        {
            let n = crate::consensus::prewarm_accepted(
                &self.task_ctx.kv_state, &self.node_id, &self.task_ctx.consensus_accepted);
            if n > 0 {
                tracing::info!(slots = n, "recovered acceptor memory from durable records");
            }
            // And which genesis attempts of each electorate group it touched (P2): the gate's record, which the
            // check for an electorate in formation reads without walking the memory.
            crate::agent::electorate::prewarm_genesis_touched(&self.task_ctx);
            // A member of a decided electorate the store records, holding no acceptor memory for its genesis, is
            // warned by name (`acceptor_guard`, detection 2 — a store emptier than the fleet's record of this node).
            crate::agent::acceptor_guard::check_at_start(&self.task_ctx);
        }
        self.prewarm_peer_localities();

        // Install the TLS identity `start_prepare` loaded and checked.
        #[cfg(feature = "tls")]
        if let Some(PreparedIdentity { tls: arc_tls, history, proof }) = identity {
            let id_key = format!("sys/identity/{}", self.node_id);
            // Post-360 plan row Q: this node's certificate record — the only source of its keys'
            // standing, and what first contact rests on. Published FIRST and unsigned, before the
            // identity is installed: it proves itself (the CA signed it), and a signed frame would be
            // dropped as from an unknown signer by every peer that has not judged it yet. In the
            // development posture `load_or_generate` re-issued the certificate for the current key
            // just now, with the URI SAN — the node re-anchors itself at every start. (The journal of
            // counted revocations, the client-certificate journal, the revoked-key refusal and the CA
            // commitment's pin ran in `prepare_identity`, before anything was published.)
            super::revocation::publish_own_certificate(&self.task_ctx, &arc_tls);
            // Before the first signed write: what is on disk is never below a stamp this node has signed.
            if let Some(p) = &self.config.persistence {
                let stamps = Arc::new(super::signed_stamps::SignedStamps::open(p.base_path.join("identity").join("signed-stamps.jsonl"), &arc_tls.node_record()));
                self.task_ctx.identity_ledger.signed_stamps.store(Some(Arc::clone(&stamps)));
                arc_tls.set_signed_stamp_sink(Arc::new(move |stamp| stamps.note(stamp)));
            }
            let _ = self.task_ctx.tls.set(Arc::clone(&arc_tls));
            super::ca_commit::publish(&self.task_ctx);
            // The older identity records — the keys and their proof sealed into one, and the pair it
            // replaced — published SIGNED now that the identity is installed. **No key is trusted
            // because of them** (3.0: the legacy class is closed for every CA). A peer that has judged
            // the certificate record verifies these frames; one that has not yet drops them as from an
            // unknown signer and takes them from anti-entropy.
            let sealed = super::helpers::encode_sealed_identity(&history, &proof);
            let sealed_key = format!("{}{}", kv_ns::IDENTITY_SIGNED, self.node_id);
            let _ = kv_set(&self.task_ctx, Arc::from(sealed_key.as_str()), Bytes::from(sealed));
            let _ = kv_set(&self.task_ctx, Arc::from(id_key.as_str()),
                           Bytes::from(history.clone()));
            let proof_key = format!("{}{}", kv_ns::IDENTITY_PROOF, self.node_id);
            let _ = kv_set(&self.task_ctx, Arc::from(proof_key.as_str()),
                           Bytes::from(proof));
            // identity-auth Phase 1b: install the anchor sink so the outbound writer
            // records each directly-connected peer's CA-validated key into the anchor
            // maps + peer_keys. Installed before any writer spawns.
            {
                let peer_keys = Arc::clone(&self.task_ctx.peer_keys);
                let anchor_keys = Arc::clone(&self.task_ctx.peer_anchor_keys);
                let sink: mycelium_core::tls::AnchorSink =
                    Arc::new(move |peer: &crate::node_id::NodeId, key: [u8; 32]| {
                        super::helpers::record_peer_anchor(&anchor_keys, &peer_keys, peer, key);
                    });
                if let Some(t) = self.task_ctx.tls.get() {
                    t.set_anchor_sink(sink);
                    // Weak: the context holds the identity, which holds these.
                    let (own, judge, proof) = (Arc::downgrade(&self.task_ctx), Arc::downgrade(&self.task_ctx), Arc::downgrade(&self.task_ctx));
                    t.set_record_hooks(
                        Arc::new(move || super::revocation::own_certificate_frame(&*own.upgrade()?)),
                        Arc::new(move |node| if let Some(ctx) = judge.upgrade() { super::revocation::judge_node(&ctx, node) }),
                        Arc::new(move |path, bytes, may_check| super::revocation::proves_itself(&*proof.upgrade()?, path, bytes, may_check)),
                    );
                    let fleet = t.fleet();
                    t.set_call_reader(Arc::new(move |kind, payload| super::gateway_caller::brings_a_record(fleet, kind, payload)));
                }
            }
            // Seed peer_keys from any sys/identity/ entries already in the local store.
            self.prewarm_peer_keys();
            // Row Q: take up this node's own revocations, then fold again.
            super::revocation::adopt_own_revocations(&self.task_ctx);
            super::revocation::refresh(&self.task_ctx);
            // A key this start replaced is retired now, with the last stamp it signed as its cut-off.
            if let Some(stamps) = self.task_ctx.identity_ledger.signed_stamps.load_full() {
                stamps.settled(|key| self.task_ctx.key_standing.is_revoked(&self.node_id, key));
            }
            if super::revocation::retire_replaced(&self.task_ctx) > 0 {
                super::revocation::refresh(&self.task_ctx);
            }
            // Identity-and-lifecycle I1: fold the client certificate records already in the store.
            super::client_cert::refresh(&self.task_ctx);
            // The members removed, from the journal and the store, before the first connection.
            super::standing::start(&self.task_ctx, &self.peer_writers, self.shutdown_tx.subscribe());
            // Watch for future identity publications from peers.
            self.start_identity_watcher();
            self.start_identity_maintenance();
        }
        // The bulk https client (R7), built by `start_prepare` once the identity was loaded.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::bulk::install_bulk_trust(&self.task_ctx, bulk_client);
        // After the TLS identity is installed (#624's review, finding 1): a write before it leaves
        // unsigned, and every TLS peer refuses an unsigned frame since row F2 — the locality entry then
        // arrived by anti-entropy only. The only write above it that leaves unsigned is the certificate
        // record, which proves itself.
        self.advertise_locality();

        // Recover the audit chain's head from this node's own persisted stream **before** anything
        // can seal — after the identity is loaded (the records are verified under its keys) and the
        // persisted state replayed. Without this a restarted node sealed seq 0 again and LWW
        // overwrote its own genesis record (see `audit::restore_chain_head`).
        // (#995's head journal was read, and opened for a sink, by `start_prepare`, #1069.)
        #[cfg(feature = "compliance")]
        let of_the_audit = audit_history.as_ref().map(|h| Arc::clone(&h.journal)).into_iter().chain(audit_head_journal.as_ref().and_then(|h| h.journal.clone())).collect();
        #[cfg(feature = "compliance")]
        if self.task_ctx.tls.get().is_some() {
            if let Some(opened) = audit_history {
                self.task_ctx.audit_history.install(opened);
            }
            super::audit::restore_chain_head(&self.task_ctx);
            if audit_head_journal.as_ref().is_some_and(|j| j.found_empty) {
                super::audit::name_the_never_journaled(&self.task_ctx);
            }
            if super::audit_start::begin(&self.task_ctx) {
                self.spawn_task(super::audit_start::settle(Arc::clone(&self.task_ctx), self.shutdown_tx.subscribe()));
            }
            let (ctx, stop) = (Arc::clone(&self.task_ctx), self.shutdown_tx.subscribe());
            self.spawn_task(super::audit_history::run(ctx, stop));
        }

        // What this node has revoked, written again where a member changed it while it was away (#1167). Here, where a start is no longer
        // refused, and with the journals read back.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::grant_revocations::start(&self.task_ctx);

        // Post-360 row K2: this node's own tally keys re-asserted before any connection comes up, so a peer's
        // collection of its old records while it was away is older than what it holds (#642's review, round 4).
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::fleet_history::reassert_own(&self.task_ctx);
        // Adopter-surface Y5: this node's exposure summary re-asserted the same way, for the same reason.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::exposure::reassert_own(&self.task_ctx);
        self.start_listener(gossip_listeners, bind_addr);
        self.start_gossip_loop();
        self.start_health_monitor();
        self.start_gc_task();
        if let Some((socket, udp_addr)) = swim_socket {
            self.start_swim_listener(socket, udp_addr);
        }
        // The calls the journal gave back are held already; their KV records are written again on a task.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::call_issuer::assert_restored(&self.task_ctx);
        #[cfg(feature = "gateway")]
        if let Some((prepared, built)) = gateway {
            let srx   = self.shutdown_tx.subscribe();
            // The routes were assembled before the boundary; they are the gateway's now.
            let _ = self.extra_routes.lock().unwrap_or_else(|e| e.into_inner()).take();
            let server = super::http::serve_gateway(prepared, built, srx);
            self.spawn_task(async move {
                if let Err(e) = server.await {
                    tracing::error!("HTTP server exited: {e}");
                }
            });
        }
        self.start_capability_group_watcher();
        // SOC 2 WS-C: audit-export drain. If an AuditSink was attached, wire the bounded channel
        // seal_and_write mirrors into, and drain it to the sink on a dedicated task (off the write
        // path). The hash-chain stays authoritative; the sink is a SIEM/WORM mirror.
        #[cfg(feature = "compliance")]
        if let Some(sink) = audit_sink {
            let (tx, mut rx) =
                tokio::sync::mpsc::channel::<super::audit::SignedAuditRecord>(4096);
            let _ = self.task_ctx.audit_sink_tx.set(tx);
            let mut srx = self.shutdown_tx.subscribe();
            let ctx = Arc::clone(&self.task_ctx);
            let mut head_journal = audit_head_journal.take();
            self.spawn_task(async move {
                // #1088: transient errors in a row since the journal's last acknowledgement (the chain state's copy is
                // what `/stats` reads; this one spares the lock on every acknowledged record).
                let mut unacked: u64 = 0;
                // The key whose certificate the sink was given last.
                let mut given: Option<mycelium_core::sig::PublicKey> = None;
                // Set from a refused append to the next acknowledged one: when to start the journal anew, and what was withheld:
                // the lowest and the highest seq, and how many. Two seals can arrive swapped, so neither is the first or the last.
                let mut down: Option<super::audit::HeadDown> = None;
                let mut withheld: Option<(u64, u64, u64)> = None;
                let withhold = |w: &mut Option<(u64, u64, u64)>, seq: u64| {
                    ctx.audit_sink_unmirrored.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    *w = Some(w.map_or((seq, seq, 1), |(low, high, n)| (low.min(seq), high.max(seq), n + 1)));
                };
                loop {
                    let rec = tokio::select! {
                        _ = srx.wait_for(|v| *v) => None,
                        rec = rx.recv() => rec,
                    };
                    let Some(r) = rec else { break };
                    // #995: the record's seq is journalled, fsynced, before it is offered; a record that cannot be
                    // journalled is not offered (counted unmirrored), so a restart never signs its seq again.
                    if let (Some(d), Some(j)) = (down, head_journal.as_mut().filter(|j| j.is_down())) {
                        // Not on the recorder's clock: whether the disk is back is not a choice of the run.
                        if !d.due(super::journal::clock_ns()) {
                            withhold(&mut withheld, r.record.seq);
                            continue;
                        }
                        let anew = tokio::select! {
                            _ = srx.wait_for(|v| *v) => Err("the node is stopping".to_string()),
                            anew = j.start_anew() => anew,
                        };
                        if let Err(e) = anew {
                            down = Some(super::audit::HeadDown::again_now(down));
                            withhold(&mut withheld, r.record.seq);
                            tracing::warn!(error = %e, withheld = withheld.map_or(0, |(_, _, n)| n),
                                "audit export: the head journal could not be started anew; no record is offered to the sink until it is \
                                 (each is counted in audit_sink_unmirrored)");
                            continue;
                        }
                    }
                    match head_journal.as_mut() {
                        Some(j) => match j.record(&ctx, &r).await {
                            Ok(()) => {
                                if down.take().is_some() {
                                    ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner()).head_journal_failed = false;
                                    let (from, to, records) = withheld.unwrap_or_default();
                                    tracing::warn!(from, to, records,
                                        "audit export: the head journal was started anew and takes records again, so mirroring resumes \
                                         (audit_head_journal_failed cleared). `records` of those from `from` to `to` were not offered to \
                                         the sink: re-export them from sys/audit/");
                                }
                                withheld = None;
                                if unacked > 0 {
                                    unacked = 0;
                                    let was_stalled = {
                                        let mut g = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
                                        g.head_journal_unacked_streak = 0;
                                        std::mem::replace(&mut g.head_journal_stalled, false)
                                    };
                                    if was_stalled {
                                        tracing::info!(seq = r.record.seq,
                                            "audit export: the head journal acknowledges again, so mirroring resumes (audit_head_journal_stalled cleared)");
                                    }
                                }
                                super::audit::export(&ctx, sink.as_ref(), &mut given, &r);
                            }
                            Err(e) => {
                                withhold(&mut withheld, r.record.seq);
                                if super::audit::HeadJournalError::of(&e).stops_mirroring() {
                                    // A poisoned or lost writer: every later record is refused too, until the journal is
                                    // started anew. Said once for each time it goes down, loudly, and flagged on `/stats`. It
                                    // supersedes a stall: a refusal is the writer answering, so the disk is not hung.
                                    unacked = 0;
                                    down = Some(super::audit::HeadDown::again_now(down));
                                    let first = {
                                        let mut g = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
                                        g.head_journal_unacked_streak = 0;
                                        g.head_journal_stalled = false;
                                        !std::mem::replace(&mut g.head_journal_failed, true)
                                    };
                                    if first {
                                        tracing::error!(seq = r.record.seq, error = %e,
                                            "audit export: the head journal refused an append, so mirroring to the sink is stopped — \
                                             no record is offered that the journal does not hold. Look at the disk. The node starts the \
                                             journal anew by itself, with a record that comes 1 s to 60 s after each failure, and then \
                                             names the seqs to re-export from sys/audit/ (audit_head_journal_failed on /stats)");
                                    }
                                    if !first {
                                        tracing::warn!(seq = r.record.seq, error = %e, "audit export: the head journal was started anew and refused an append again");
                                    }
                                } else {
                                    // #1088: a full queue or a lost acknowledgement leaves the writer running, so
                                    // only this record is withheld; `head_journal_failed` stays as it was. A run of
                                    // them is a disk that may be hung, flagged apart and cleared by the next `Ok`.
                                    unacked += 1;
                                    let stalled_now = {
                                        let mut g = ctx.audit_chain.lock().unwrap_or_else(|e| e.into_inner());
                                        g.head_journal_unacked_streak = unacked;
                                        unacked >= super::audit::HEAD_JOURNAL_STALLED_AFTER
                                            && !std::mem::replace(&mut g.head_journal_stalled, true)
                                    };
                                    if stalled_now {
                                        tracing::error!(seq = r.record.seq, error = %e, unacknowledged = unacked,
                                            "audit export: the head journal has not acknowledged {unacked} records in a row: its disk may be \
                                             hung; mirroring is withheld until it acknowledges again (audit_head_journal_stalled on /stats)");
                                    }
                                    tracing::warn!(seq = r.record.seq, error = %e,
                                        "audit export: the head journal did not acknowledge the record (transient), so it was not \
                                         offered; mirroring continues with the next record (counted in audit_sink_unmirrored)");
                                }
                            }
                        },
                        None => super::audit::export(&ctx, sink.as_ref(), &mut given, &r),
                    }
                }
                // #989: what is still queued when the drain stops is not mirrored — counted, as a seal that finds
                // the channel closed from here on is by `seal_and_write`.
                rx.close();
                while rx.try_recv().is_ok() {
                    ctx.audit_sink_unmirrored.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
        // Once the sink takes records, for it is to have these too.
        #[cfg(feature = "compliance")]
        if self.task_ctx.tls.get().is_some() {
            super::audit::tell_what_was_cut(&self.task_ctx, of_the_audit, kv_to_tell);
        }
        // After the drain, so that a sink gets the record this may seal.
        #[cfg(feature = "compliance")]
        super::audit::link_under_current_key(&self.task_ctx);
        // M7 (WS-C) distributed rate-limiting decider — only when rate observation is enabled.
        if self.task_ctx.config.rate_observation_enabled {
            let ctx = Arc::clone(&self.task_ctx.core);
            let srx = self.shutdown_tx.subscribe();
            self.spawn_task(mycelium_core::rate::run_rate_decider(ctx, srx));
        }
        // Legible-Emergence — emergent-condition detector loop (Phase 1) + cross-node explain
        // responder (Phase 3), only when enabled.
        if self.task_ctx.config.emergent_detectors_enabled {
            let ctx = Arc::clone(&self.task_ctx);
            let srx = self.shutdown_tx.subscribe();
            self.spawn_task(super::emergent::run_emergent_detectors(ctx, srx));
            let ctx = Arc::clone(&self.task_ctx);
            let srx = self.shutdown_tx.subscribe();
            let rx  = super::emergent::explain_rx(&self.task_ctx);
            self.spawn_task(super::emergent::run_explain_responder(ctx, rx, srx));
        }
        // M10.2 (WS-C) live timing reconfiguration — the TimingIntent reconciler. Inert until an
        // intent is published; an evaporated intent self-heals to the static baseline.
        super::timing_governor::spawn_timing_reconciler(&self.task_ctx);
        // Readiness: the node has completed startup and its HARD state (KV, signals, membership)
        // serves now, so it is ready to receive traffic. Previously this flag flipped only on the
        // first `run_kv_persist_task` advertisement tick, so a node that advertises NO soft state (a
        // pure KV/signal node — no capabilities, no locality) was never ready and `/ready` returned
        // 503 forever, blocking deploys of that shape (audit 2026-07-15 pass 4). Soft-state discovery
        // (capabilities) is the resolver's eventually-consistent concern — freshness + retry — not a
        // precondition for routing traffic to a node that already serves. Set here so *every* started
        // node reports ready; capability advertisement remains an independent, incremental gossip.
        self.task_ctx.soft_state_advertised.store(true, Ordering::Release);
        // Item 7 (gateway caller identity): publish the caller-context marker. A
        // gateway dispatches to this node only because this key exists — it says "my RPC receive
        // path strips and verifies the `GatewayCaller` envelope". Self-owned under the `sys/`
        // tripwire. Written by every node, gateway or not: any node can serve a tool or a skill.
        //
        // Written LAZILY — once a peer is connected, or after a short grace period — never inside
        // `start()`: a gossip write fans out to the *bootstrap* peers too (`tasks.rs`), and a peer
        // that is not listening yet puts this node's outbound writer to it into reconnect backoff,
        // during which every later frame to that peer is dropped (`writer.rs`). Found 2026-09-13 by
        // `distributed_lock_grants_single_holder_under_race`: the first-started node's commit keys
        // never reached its peer. The hazard is core's and predates this marker (any KV write
        // immediately after `start()` with a not-yet-up bootstrap peer hits it); the marker simply
        // must not be the write that trips it. `provider_enforces_context` treats self as enforcing,
        // so a single-node gateway needs no marker at all.
        {
            let ctx = Arc::clone(&self.task_ctx);
            let key: Arc<str> = Arc::from(super::gateway_caller::marker_key(&self.node_id).as_str());
            let mut srx = self.shutdown_tx.subscribe();
            self.spawn_task(async move {
                // The task set is drained at shutdown: a node that stops before any peer connects
                // must not hold shutdown for the grace period (tuple-space
                // `shutdown_with_parked_take_waiter_is_prompt` caught exactly that).
                // Steps of a recorded grid, as the tally heartbeat's: what follows reads the clock, so where the wait ends has a place in a
                // recording.
                let mut grace = mycelium_core::sim_seam::sleep_grid_ms("caller-context-marker-grace", 200);
                for _ in 0..25 {
                    if !ctx.peers.pin().is_empty() { break; }
                    tokio::select! { biased;
                        _ = srx.wait_for(|v| *v) => return,
                        _ = grace.step() => {}
                    }
                }
                if *srx.borrow() { return; }
                // Already written by an advertisement, if one came first (#794's review, K2).
                let _ = key;
                // The name first: whoever chooses this node by its marker then knows which process a call is for.
                super::gateway_caller::publish_process_name(&ctx);
                super::gateway_caller::publish_caller_context_marker(&ctx);
                // #802's review, M1: the marker now decides whether a gateway chooses this node at all, and any member
                // can tombstone it. This node keeps its own promise visible: each tick re-asserts it (a no-op while the
                // store holds this node's value), so a tombstone hides the node for at most one period, not until a
                // restart.
                let mut ticker = mycelium_core::sim_seam::interval_ms(
                    "caller-context-marker", super::gateway_caller::marker_refresh_ms(&ctx),
                    tokio::time::MissedTickBehavior::Skip,
                );
                loop {
                    tokio::select! { biased;
                        _ = srx.wait_for(|v| *v) => return,
                        _ = ticker.tick() => {
                            super::gateway_caller::publish_caller_context_marker(&ctx);
                            super::gateway_caller::publish_process_name(&ctx);
                        }
                    }
                }
            });
        }
        // Item 1 PR 4b: serve the persisted-by-peer query. Registered by every node, gateway or
        // not — any node can hold a replica, so any node may be asked. The loop ends on its own
        // when the agent shuts down (`rpc_rx` yields `None`), so it holds nothing open.
        super::replica_sync::serve(self);
        #[cfg(feature = "compliance")]
        super::audit_witness::serve(self);
        #[cfg(feature = "compliance")]
        super::audit_start::serve(self);
        // Identity-and-lifecycle I4, PR 3: serve the cancel-forward — a gateway cancelling a call it sent here. Every
        // node, so a node with no execution authority answers `no_authority` rather than leaving the gateway to time
        // out.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::call_cancel::serve(self);
        // Post-360 row K2: this node's fleet-tally heartbeat — from start, whether or not it ever admits under a
        // tally rule, so its peers can tell a node that has nothing to report from one they cannot hear (review
        // finding 3); it says whether this node enforces.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::fleet_history::start_heartbeat(&self.task_ctx);
        // `[[mcp_bridge]]`: each declared server bridged, and kept bridged, by a supervisor of its own — once per node.
        #[cfg(feature = "gateway")]
        super::mcp_declared::start(&self.task_ctx);
        info!(wire_version = mycelium_core::framing::WIRE_VERSION, wire_digest = mycelium_core::framing::WIRE_DIGEST,
            "Gossip agent started: {}", self.node_id);
    }

    /// Spawns the background task that keeps this node's `grp/` membership in
    /// sync with the `cap-group/` definitions whose filter matches its own
    /// capabilities (Phase 3h watcher), and its `gcap/` projections in sync with
    /// its membership of governed groups (ER9) — so it also wakes on this node's
    /// own `grp/` entries and on the membership intents, into the same debounce.
    fn start_capability_group_watcher(&self) {
        let def_rx      = kv_subscribe_prefix(&self.task_ctx, Arc::<str>::from("cap-group/"));
        let own_prefix  = Arc::<str>::from(format!("cap/{}/", self.node_id).as_str());
        let own_rx      = kv_subscribe_prefix(&self.task_ctx, own_prefix);
        let own_grp     = format!("/{}", self.node_id);
        let grp_rx      = super::helpers::kv_subscribe_prefix_with_predicate(
            &self.task_ctx, Arc::<str>::from("grp/"), move |k| k.ends_with(own_grp.as_str()));
        let intent_rx   = kv_subscribe_prefix(
            &self.task_ctx, Arc::<str>::from(super::membership_governor::MEMBERSHIP_PREFIX));
        let shutdown_rx = self.shutdown_tx.subscribe();
        let ctx         = Arc::clone(&self.task_ctx);
        let own_node_id = self.node_id.clone();
        let wakes = super::emergent_groups::WatcherWakes { defs: def_rx, own: own_rx, grp: grp_rx, intents: intent_rx };
        self.spawn_task(super::emergent_groups::watch_capability_group_definitions(
            ctx, own_node_id, wakes, shutdown_rx,
        ));
    }

    /// Bind the gossip listeners — one per accept task, sharing the address by `SO_REUSEPORT` on unix — listening,
    /// before `start()` replays or spawns anything (#1062). A failure names the address and keeps the `Io` kind.
    async fn bind_gossip_listeners(&self, addr: SocketAddr) -> Result<Vec<tokio::net::TcpListener>, GossipError> {
        #[cfg(unix)]
        let n_listeners = self.task_ctx.gossip_txs.len().clamp(1, 4);
        #[cfg(not(unix))]
        let n_listeners: usize = 1;
        let mut listeners = Vec::with_capacity(n_listeners);
        for _ in 0..n_listeners {
            listeners.push(new_listener(addr, self.config.tcp_accept_backlog).await.map_err(|e| match e {
                GossipError::Io(e) => GossipError::Io(std::io::Error::new(e.kind(), format!("the gossip listener cannot bind {addr}: {e}"))),
                other => other,
            })?);
        }
        Ok(listeners)
    }

    /// Spawn an accept task on each listener [`Self::bind_gossip_listeners`] bound.
    fn start_listener(&self, listeners: Vec<tokio::net::TcpListener>, addr: SocketAddr) {
        let n_listeners = listeners.len();
        info!("Listening on {} ({} accept task{})",
            addr, n_listeners, if n_listeners == 1 { "" } else { "s" });

        let conn = ConnContext {
            task_ctx:        Arc::clone(&self.task_ctx.core),
            peers:           Arc::clone(&self.peers),
            shutdown:        Arc::clone(&self.shutdown_tx),
            peer_writers:    Arc::clone(&self.peer_writers),
            backoff:         Duration::from_secs(self.task_ctx.hot.reconnect_backoff_secs(self.config.reconnect_backoff_secs)),
            n_shards:        self.task_ctx.gossip_txs.len(),
            intern_keys:     self.config.intern_keys,
            intern_max_keys: self.config.intern_max_keys,
            max_peers:           self.config.max_peers,
            writer_timing:       mycelium_core::writer::WriterTiming::from_config(&self.config)
                .counting_bounds(&self.task_ctx.transport_bounds),
            peer_list_tx:        self.peer_list_tx.clone(),
        };
        let lctx = ListenerContext {
            conn,
            conn_sem:       Arc::new(Semaphore::new(self.config.max_connections)),
            listener_alive: Arc::clone(&self.listener_alive),
            max_conn:       self.config.max_connections,
            addr,
            tcp_backlog:    self.config.tcp_accept_backlog,
            tls:            self.task_ctx.tls.get().cloned(),
        };

        let mut handles = self.task_handles_lock();
        for listener in listeners {
            handles.spawn(run_listener_task(listener, lctx.clone()));
        }
    }

    fn start_gossip_loop(&self) {
        let ctx = super::tasks::GossipShardContext {
            self_id:         self.node_id.clone(),
            names:           Arc::clone(&self.task_ctx.names),
            seek_name:       { let ctx = Arc::clone(&self.task_ctx); Arc::new(move |peer: &crate::node_id::NodeId| mycelium_core::ops::seek_process(&ctx, peer)) },
            bootstrap_peers: Arc::clone(&self.bootstrap_peers),
            peer_writers:    Arc::clone(&self.peer_writers),
            pinned_peers:    Arc::clone(&self.pinned_peers),
            electorate_routes: Arc::clone(&self.task_ctx.electorate_routes),
            prefix_index:    Arc::clone(&self.kv_state.prefix_index),
            grp_generation:  Arc::clone(&self.kv_state.grp_generation),
            self_locality:   self.self_locality(),
            peer_localities: Arc::clone(&self.kv_state.peer_localities),
            backoff:         Duration::from_secs(self.task_ctx.hot.reconnect_backoff_secs(self.config.reconnect_backoff_secs)),
            idle_timeout:    mycelium_core::writer::WriterTiming::from_config(&self.config)
                .counting_bounds(&self.task_ctx.transport_bounds),
            max_forwarding_peers:   self.config.max_forwarding_peers,
            group_aware_forwarding: self.config.group_aware_forwarding,
            epidemic_extra_peers:   self.config.epidemic_extra_peers,
            dropped_frames:             Arc::clone(&self.kv_state.dropped_frames),
            unsent:                     self.task_ctx.gossip_txs.unsent().clone(),
            individual_flood_fallbacks: Arc::clone(&self.kv_state.individual_flood_fallbacks),
            shutdown_tx:    Arc::clone(&self.shutdown_tx),
            hot:            Arc::clone(&self.task_ctx.hot),
            tls:            self.task_ctx.tls.get().cloned(),
            calls:          self.task_ctx.transport_bounds.calls.get().cloned(),
        };

        let rxs = self.gossip_rxs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .expect("gossip loop started twice");
        for (shard_idx, gossip_rx) in rxs.into_iter().enumerate() {
            self.spawn_task(run_gossip_shard(
                shard_idx,
                mycelium_core::outbound::CountedRx::new(gossip_rx, self.task_ctx.gossip_txs.unsent().clone()),
                self.peer_list_tx.subscribe(),
                Arc::clone(&self.shard_alive[shard_idx]),
                ctx.clone(),
            ));
        }
    }

    /// From here on this process takes part in no vote ([`votes_withheld`](Self::votes_withheld)), and says so once.
    fn withhold_votes(&self, why: String) {
        warn!("consensus: this node takes part in NO VOTE under its name {}, now and after every restart: what it promised and accepted may be lost ({why}). \
            It serves everything else. To have a voter in its place, retire it from its groups and electorates and take in a new node under a new name", self.node_id);
        let _ = self.task_ctx.votes_withheld.set(why);
    }

    /// Why this node takes part in no vote, if it does not: a start set its files aside, or could not repair them
    /// ([`OnUnreadable::Quarantine`](crate::config::OnUnreadable::Quarantine)), and what it promised and accepted as a voter was in them. It
    /// answers no proposer and proposes nothing (`Timeout` at once). Nothing in the library ends it. Known once `start()` has returned;
    /// also `votes_withheld` on `GET /stats`.
    pub fn votes_withheld(&self) -> Option<&str> {
        self.task_ctx.votes_withheld.get().map(String::as_str)
    }

    /// Bind the gateway's port and resolve its TLS material, so a busy port or an unreadable
    /// certificate is `start()`'s error and never a dead task behind a node that reports ready
    /// (`gw.tls_runtime`, plan §8) — before `start()` replays its store or spawns a loop (#1062).
    #[cfg(feature = "gateway")]
    fn bind_gateway(&self, port: u16) -> Result<super::http::PreparedGateway, GossipError> {
        let http_addr: std::net::IpAddr = self.config.http_addr.parse().map_err(|_| {
            GossipError::InvalidField {
                field:  "http_addr",
                reason: format!("'{}' is not a valid IP address", self.config.http_addr),
            }
        })?;
        let http_bind = SocketAddr::new(http_addr, port);
        super::http::prepare_gateway(http_bind, &self.task_ctx).map_err(|e| GossipError::InvalidField {
            field:  "gateway",
            reason: format!("the gateway cannot come up on {http_bind}: {e}"),
        })
    }

    /// Bind the SWIM UDP socket (WS-B M5), before `start()` spawns anything (#1062). The UDP
    /// socket uses the same port number as the gossip TCP port unless `swim_udp_port` overrides it.
    async fn bind_swim_socket(&self, tcp_bind: SocketAddr) -> Result<(Arc<tokio::net::UdpSocket>, SocketAddr), GossipError> {
        let port = self.config.swim_udp_port.unwrap_or(self.config.bind_port);
        let udp_addr = SocketAddr::new(tcp_bind.ip(), port);
        let socket = tokio::net::UdpSocket::bind(udp_addr).await.map_err(GossipError::Io)?;
        Ok((Arc::new(socket), udp_addr))
    }

    /// Spawn the SWIM listener + prober on the socket [`Self::bind_swim_socket`] bound. The listener
    /// reflects/relays probes; the prober periodically probes a random peer (direct → indirect) and
    /// refreshes its liveness in the `peers` map, so the health monitor's staleness eviction works off
    /// UDP probing.
    fn start_swim_listener(&self, socket: Arc<tokio::net::UdpSocket>, udp_addr: SocketAddr) {
        let _ = self.swim_socket.set(Arc::downgrade(&socket));
        use std::sync::atomic::AtomicBool;
        use std::time::Duration;
        let state = mycelium_core::swim::SwimState::with_health(
            socket,
            self.node_id.clone(),
            Arc::clone(&self.peers),
            Arc::clone(&self.peer_writers),
            self.config.swim_gossip_updates,
            self.peer_list_tx.clone(),
            self.config.gossip_fanout,
            self.config.max_active_connections,
            // §9 O15 (#868): the local health the read loop stamps accepted frames into.
            Arc::clone(&self.task_ctx.swim_health),
        );
        // Closure plan C5 on the UDP path: SWIM never probes, relays for or re-admits a removed
        // member (#801's review, F2).
        state.set_removed(Arc::clone(&self.task_ctx.removed));
        // A datagram does not prove who sent it. With [tls], who is of the fleet is known by its certificate record.
        if self.config.tls.is_some() {
            let core = Arc::clone(&self.task_ctx.core);
            #[cfg(feature = "tls")]
            state.set_member(move |node| core.standing_of(node, mycelium_core::sim_seam::wall_now_ms()));
            #[cfg(not(feature = "tls"))]
            state.set_member(move |node| !core.trusted_keys(node).is_empty());
        }
        self.task_ctx.swim_health.set_table(&state);
        // B1, M3: a member SWIM confirms dead loses its control lane with its data writer.
        state.set_control_lane(Arc::clone(&self.task_ctx.control_lane));
        state.set_transport_bounds(Arc::clone(&self.task_ctx.transport_bounds));
        let probe_timeout = Duration::from_millis(self.config.swim_probe_timeout_ms);

        self.spawn_task(mycelium_core::swim::run_swim_listener(
            Arc::clone(&state),
            Arc::clone(&self.shutdown_tx),
            Arc::new(AtomicBool::new(false)),
            probe_timeout,
        ));
        self.spawn_task(mycelium_core::swim::run_swim_prober(
            state,
            Arc::clone(&self.bootstrap_peers),
            Arc::clone(&self.shutdown_tx),
            Arc::new(AtomicBool::new(false)),
            Duration::from_millis(self.config.swim_probe_interval_ms),
            probe_timeout,
            self.config.swim_indirect_probes,
            Duration::from_millis(self.config.swim_suspicion_timeout_ms),
        ));
        tracing::info!("SWIM failure detector active on udp://{udp_addr}");
    }

    fn start_health_monitor(&self) {
        self.spawn_task(run_health_monitor(super::tasks::HealthMonitorContext {
            health:          Arc::clone(&self.task_ctx.swim_health),
            route_asks:      Arc::clone(&self.task_ctx.transport_bounds.route_asks),
            names:           Arc::clone(&self.task_ctx.names),
            own_ttl:         self.config.default_ttl,
            node_id:         self.node_id.clone(),
            bootstrap_peers: Arc::clone(&self.bootstrap_peers),
            peers:           Arc::clone(&self.peers),
            peer_writers:    Arc::clone(&self.peer_writers),
            control_lane:    Arc::clone(&self.task_ctx.control_lane),
            peer_list_tx:    self.peer_list_tx.clone(),
            hlc:             Arc::clone(&self.task_ctx.hlc),
            kv_state:        Arc::clone(&self.kv_state),
            hash_acc:        Arc::clone(&self.kv_state.hash_acc),
            dropped_frames:  Arc::clone(&self.kv_state.dropped_frames),
            unsent:          self.task_ctx.gossip_txs.unsent().clone(),
            signal_handlers: Arc::clone(&self.task_ctx.signal_handlers),
            interval_secs:           self.config.health_check_interval_secs,
            backoff:                 Duration::from_secs(self.task_ctx.hot.reconnect_backoff_secs(self.config.reconnect_backoff_secs)),
            idle_timeout:            mycelium_core::writer::WriterTiming::from_config(&self.config)
                .counting_bounds(&self.task_ctx.transport_bounds),
            peer_eviction_intervals: self.config.peer_eviction_intervals,
            ping_peer_sample_size:   self.config.ping_peer_sample_size,
            max_active_connections:  self.config.max_active_connections,
            gossip_fanout:           self.config.gossip_fanout,
            swim_enabled:            self.config.swim_failure_detector,
            health_check_max_jitter: self.config.health_check_max_jitter_ms,
            signal_window_secs:      self.config.signal_window_secs,
            shutdown_tx:          Arc::clone(&self.shutdown_tx),
            hot:                  Arc::clone(&self.task_ctx.hot),
            health_monitor_alive: Arc::clone(&self.health_monitor_alive),
            depin_rounds:         Arc::clone(&self.depin_rounds),
            electorate_routes:    Arc::clone(&self.task_ctx.electorate_routes),
            tls:                  self.task_ctx.tls.get().cloned(),
        }));
    }

    fn start_gc_task(&self) {
        self.spawn_task(run_gc_task(self.gc_context()));
    }

    pub(super) fn gc_context(&self) -> super::tasks::GcContext {
        super::tasks::GcContext {
            node_id:         self.node_id.clone(),
            kv_state:        Arc::clone(&self.kv_state),
            live_entries:    Arc::clone(&self.live_entries),
            seen:            Arc::clone(&self.task_ctx.seen),
            peer_writers:    Arc::clone(&self.peer_writers),
            control_lane:    Arc::clone(&self.task_ctx.control_lane),
            signal_boundary: Arc::clone(&self.task_ctx.signal_boundary),
            interval_secs:      self.config.health_check_interval_secs,
            default_ttl:        self.config.default_ttl,
            propagation_window: self.config.propagation_window_secs,
            max_seen_entries:   self.config.max_seen_entries,
            intern_max_keys:    self.config.intern_max_keys,
            shutdown_tx: Arc::clone(&self.shutdown_tx),
            gc_alive:    Arc::clone(&self.gc_alive),
        }
    }

    /// Seeds `signal_handlers.sender_log` from `sys/quorum/` Layer I entries written
    /// during the previous run. Called once in `start()` so `quorum()` returns a correct
    /// result on the first call after a process restart rather than always returning false.
    pub(crate) fn warm_quorum_from_layer1(&self) {
        use std::time::{SystemTime, UNIX_EPOCH};
        use crate::node_id::NodeId;
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let window_ms = self.config.signal_window_secs * 1000;
        use crate::signal::kv_ns;
        let prefix = kv_ns::QUORUM;
        for (key, bytes) in kv_scan_prefix(&self.task_ctx, prefix) {
            let Some(tail) = key.strip_prefix(prefix) else { continue };
            // Key format: sys/quorum/{kind}/{sender_id}
            // rfind('/') splits on the last segment, which is always the sender_id.
            let Some(slash) = tail.rfind('/') else { continue };
            let kind: std::sync::Arc<str> = std::sync::Arc::from(&tail[..slash]);
            let sender_str = &tail[slash + 1..];
            let Ok(sender) = sender_str.parse::<NodeId>() else { continue };
            if bytes.len() < 8 { continue; }
            let written_at_ms = u64::from_le_bytes(bytes[..8].try_into().expect("infallible: WAL quorum entries are always exactly 8-byte timestamps"));
            let age_ms = now_ms.saturating_sub(written_at_ms);
            if age_ms > window_ms { continue; }
            self.task_ctx.signal_handlers.seed_sender_log(kind, sender, age_ms);
        }
    }

    pub(crate) fn rehydrate_boundary_from_kv(&self) {
        let node_id_str = self.node_id.to_string();
        let mut bnd = self.task_ctx.signal_boundary.write();
        reconcile_boundary_from_store(&self.kv_state.store, &mut bnd, &node_id_str);
    }

    /// Publishes this node's [`LocalityPath`](crate::locality::LocalityPath) under
    /// `cap/{node_id}/locality/self` so peers can discover its topology address.
    ///
    /// When `config.locality_path` is empty nothing is published — and this node **withdraws** any
    /// `cap/{self}/locality/self` it holds, at start and whenever one lands in its store afterwards
    /// (ER38, R11-05; the round-1 review of #967). After an ungraceful stop, a restart with the
    /// locality removed from the configuration otherwise kept the old one: in its own store when it
    /// persists, or on its peers — arriving back by anti-entropy after start — when it does not, and the
    /// key has no refresh to age out. The node is the only party whose promise that key states, so
    /// withdrawing a stale one is its own act wherever the record comes from; not a guard on anyone's
    /// write (a peer's copy is applied first, then superseded). Tombstoned at shutdown by the `cap/{self}/`
    /// sweep in [`Self::shutdown_with_timeout`].
    pub(crate) fn advertise_locality(&self) {
        let key: Arc<str> = Arc::from(format!("cap/{}/locality/self", self.node_id).as_str());
        if self.config.locality_path.is_empty() {
            // Subscribed before the first check, so a record landing between the two is seen.
            let mut rx = kv_subscribe_prefix(&self.task_ctx, Arc::clone(&key));
            withdraw_own_locality(&self.task_ctx, &key);
            let ctx = Arc::clone(&self.task_ctx);
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            self.spawn_task(async move {
                loop {
                    tokio::select! { biased;
                        _ = shutdown_rx.wait_for(|v| *v) => break,
                        res = rx.changed() => {
                            if res.is_err() { break; }
                            withdraw_own_locality(&ctx, &key);
                        }
                    }
                }
            });
            return;
        }
        let loc = crate::locality::LocalityPath::new(self.config.locality_path.iter().cloned());
        let _ = kv_set(&self.task_ctx, key, loc.encode());
    }

    /// Walks `cap/*/locality/self` in the local KV view once at startup and
    /// populates `kv_state.peer_localities` from any entries already present.
    /// Without this, the `peer_localities` cache is cold until the first
    /// fresh write or anti-entropy round, which means locality-aware
    /// resolution (`resolve_with_locality`, `signal_wired_via_locality`)
    /// silently scores every provider at depth 0 in the warm-up window.
    pub(crate) fn prewarm_peer_localities(&self) {
        let prefix = "cap/";
        let suffix = "/locality/self";
        let guard = self.kv_state.peer_localities.pin();
        for (key, bytes) in kv_scan_prefix(&self.task_ctx, prefix) {
            // Same shape-check that apply_and_notify does for live writes.
            let Some(rest) = key.strip_prefix(prefix) else { continue };
            let Some(node_id_str) = rest.strip_suffix(suffix) else { continue };
            if node_id_str.contains('/') { continue; }
            let Ok(node_id) = node_id_str.parse::<crate::node_id::NodeId>() else { continue };
            let Some(loc) = crate::locality::LocalityPath::decode(&bytes) else { continue };
            guard.insert(node_id, loc);
        }
    }

    /// Reads every node's identity already in the local store and merges its verified keys into
    /// `task_ctx.peer_keys`. Called at startup after TLS is initialised, before listeners are spawned.
    ///
    /// A node is **found** by either record — the legacy `sys/identity/{n}` or the sealed
    /// `sys/identity-signed/{n}` — since #611's second review: at a TLS node (since row F2, always) a node's
    /// bare record is refused at gossip (it is not self-authenticating) and arrives by anti-entropy,
    /// while its sealed record is the one unsigned frame a TLS node accepts, so first contact rests on
    /// the sealed record. Tombstones are not read: a tombstone removes nobody's keys
    /// ([`identity_resync`]).
    #[cfg(feature = "tls")]
    fn prewarm_peer_keys(&self) {
        let require = self.task_ctx.config.require_identity_proofs;
        let mut nodes: Vec<crate::node_id::NodeId> = Vec::new();
        for prefix in [kv_ns::IDENTITY, kv_ns::IDENTITY_SIGNED] {
            for (key, _) in kv_scan_prefix(&self.task_ctx, prefix) {
                if let Some(n) = key.strip_prefix(prefix).and_then(|s| s.parse::<crate::node_id::NodeId>().ok())
                    && !nodes.contains(&n)
                {
                    nodes.push(n);
                }
            }
        }
        for node_id in nodes {
            let get = |prefix: &str| kv_get(&self.task_ctx, &format!("{prefix}{node_id}"));
            identity_resync(
                &self.task_ctx.peer_keys, &self.task_ctx.peer_anchor_keys, &self.task_ctx.key_standing,
                &self.task_ctx.identity_anchor_conflicts,
                &node_id, get(kv_ns::IDENTITY), get(kv_ns::IDENTITY_SIGNED), get(kv_ns::IDENTITY_PROOF), require);
        }
        // Post-360 plan row Q: standing and revocations from the store's certificate records,
        // revocations and journal — computed whole, before any verifier reads it.
        super::revocation::refresh(&self.task_ctx);
    }

    /// Post-360 plan row Q: the owner's side, on the timer seam — every `max(60 s,
    /// health_check_interval_secs)`, republish this node's certificate and revocation records if they
    /// are missing or overwritten, and fold again (so a certificate issued ahead of the clock is
    /// re-judged once the clock reaches it).
    #[cfg(feature = "tls")]
    fn start_identity_maintenance(&self) {
        let ctx = Arc::clone(&self.task_ctx);
        let mut shutdown_rx = self.shutdown_tx.subscribe();
        let period_ms = self.task_ctx.config.health_check_interval_secs.max(60).saturating_mul(1000);
        self.spawn_task(async move {
            let mut tick = mycelium_core::sim_seam::interval_ms("identity/maintenance", period_ms, tokio::time::MissedTickBehavior::Skip);
            tick.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.wait_for(|v| *v) => break,
                    _ = tick.tick() => {}
                }
                super::renewal::round(&ctx);
                super::ca_ended::republish(&ctx);
                super::standing::republish(&ctx);
                super::revocation::republish_own(&ctx, &ctx.identity_ledger);
                super::revocation::refresh(&ctx);
                super::revocation::retire_replaced(&ctx);
                // Identity-and-lifecycle I1: re-judge client certificates and republish this gateway's own records.
                super::client_cert::refresh(&ctx);
                // I2 (PR 2b): compare the commitments the KV carries with this node's pin (detection only).
                super::ca_commit::scan(&ctx);
            }
        });
    }

    /// Subscribes to `sys/identity*` changes and mirrors verified keys into `task_ctx.peer_keys` as
    /// peers publish them. On each notification, re-scans the identity records of every node found
    /// by either record ([`Self::prewarm_peer_keys`]). **A tombstone removes no keys** (#611's second
    /// review): one tombstone of `sys/identity/{n}` — unsigned, or signed by any member as itself —
    /// used to drop `n`'s keys here, after which `n`'s signed writes were dropped as from an unknown
    /// signer. A node's keys leave only through membership removal (the ledger, refused at the
    /// handshake and the connection) or a verified rotation, which accumulates.
    #[cfg(feature = "tls")]
    fn start_identity_watcher(&self) {
        // The broader `sys/identity` prefix (no trailing slash) covers `sys/identity/`,
        // `sys/identity-proof/` and `sys/identity-signed/`, so a record arriving after another
        // re-validates the node.
        let mut rx      = kv_subscribe_prefix(&self.task_ctx, Arc::<str>::from("sys/identity"));
        // Post-360 plan row Q: a certificate record (`sys/identity-cert/`, inside the prefix above) or a
        // revocation arriving refolds key standing; and a change to this node's own records republishes
        // them if they were overwritten or tombstoned.
        let mut rev_rx  = kv_subscribe_prefix(&self.task_ctx, Arc::<str>::from(super::revocation::REVOCATION_PREFIX));
        let mut ca_rx   = kv_subscribe_prefix(&self.task_ctx, Arc::<str>::from(mycelium_core::tls::ca_revocation::CA_REVOCATION_PREFIX));
        // Identity-and-lifecycle I1: a client certificate record arriving raises its principal's mark at once, so a
        // newer record overwritten before anyone asks about its key still supersedes the older key.
        let mut client_rx = kv_subscribe_prefix(&self.task_ctx, Arc::<str>::from(super::client_cert::CLIENT_CERT_PREFIX));
        // I2 (PR 2b): a commitment arriving in the KV is compared with this node's pin at once (detection only), and
        // this node's own copy is republished if it was overwritten or removed.
        let mut commit_rx = kv_subscribe_prefix(&self.task_ctx, Arc::<str>::from(super::ca_commit::CA_COMMIT_PREFIX));
        let shutdown_rx = self.shutdown_tx.subscribe();
        let peer_keys   = Arc::clone(&self.task_ctx.peer_keys);
        let anchor_keys = Arc::clone(&self.task_ctx.peer_anchor_keys);
        let standing    = Arc::clone(&self.task_ctx.key_standing);
        let conflicts   = Arc::clone(&self.task_ctx.identity_anchor_conflicts);
        let require_proofs = self.task_ctx.config.require_identity_proofs;
        let kv_state    = Arc::clone(&self.kv_state);
        let ctx         = Arc::clone(&self.task_ctx);
        self.spawn_task(async move {
            let mut shutdown_rx = shutdown_rx;
            let resync = || {
                // Re-sync from one store snapshot, so a decision never straddles a write.
                let store_guard = kv_state.store.pin();
                let mut nodes: Vec<crate::node_id::NodeId> = Vec::new();
                for (key, entry) in store_guard.iter() {
                    if entry.data.is_none() { continue; }
                    let found = [kv_ns::IDENTITY, kv_ns::IDENTITY_SIGNED].iter()
                        .find_map(|p| key.strip_prefix(p))
                        .and_then(|s| s.parse::<crate::node_id::NodeId>().ok());
                    if let Some(n) = found && !nodes.contains(&n) { nodes.push(n); }
                }
                // In node order, not the store's per-process one (#700's review, finding 2).
                nodes.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
                for node_id in nodes {
                    let get = |prefix: &str| store_guard.get(format!("{prefix}{node_id}").as_str()).and_then(|e| e.data.clone());
                    identity_resync(&peer_keys, &anchor_keys, &standing, &conflicts, &node_id,
                        get(kv_ns::IDENTITY), get(kv_ns::IDENTITY_SIGNED), get(kv_ns::IDENTITY_PROOF), require_proofs);
                }
                drop(store_guard);
                super::revocation::republish_own(&ctx, &ctx.identity_ledger);
                super::revocation::refresh(&ctx);
                // An earlier certificate of this node's own may have come from a peer.
                super::revocation::retire_replaced(&ctx);
            };
            // **After each piece of work this task rests for as long as it took**, so a member that writes records without
            // end keeps it busy half the time and no more. What changes meanwhile is not lost: each of these channels
            // remembers that something changed, and one pass takes up all of it. Whoever waits for an answer of its own
            // folds on its own thread, and never rests (`revocation::refresh_through`, `GossipAgent::change_roots`).
            let mut rest_ms = 0;
            loop {
                if rest_ms > 0 {
                    tokio::select! { biased;
                        _ = shutdown_rx.wait_for(|v| *v) => break,
                        _ = mycelium_core::sim_seam::sleep_ms("identity/watcher-rest", rest_ms) => {}
                    }
                }
                // Which kind woke it, and then every other that has something: were only the first served, a kind that changes
                // without a pause would starve those after it.
                let (mut identity, mut revocation, mut by_ca, mut client, mut commitment) = (false, false, false, false, false);
                let open = tokio::select! { biased;
                    _ = shutdown_rx.wait_for(|v| *v) => break,
                    res = rx.changed() => { identity = true; res.is_ok() }
                    res = rev_rx.changed() => { revocation = true; res.is_ok() }
                    res = ca_rx.changed() => { by_ca = true; res.is_ok() }
                    _ = ctx.identity_ledger.more.notified() => { by_ca = true; true }
                    res = client_rx.changed() => { client = true; res.is_ok() }
                    res = commit_rx.changed() => { commitment = true; res.is_ok() }
                };
                if !open {
                    break;
                }
                for (due, rx) in [(&mut identity, &mut rx), (&mut revocation, &mut rev_rx), (&mut by_ca, &mut ca_rx), (&mut client, &mut client_rx), (&mut commitment, &mut commit_rx)] {
                    if rx.has_changed().unwrap_or(false) {
                        rx.mark_unchanged();
                        *due = true;
                    }
                }
                let began = mycelium_core::sim_seam::mono_now_ns();
                // Those that take no signature of the pile first. `resync` ends with what the other two do.
                if client {
                    super::client_cert::refresh(&ctx);
                }
                if commitment {
                    super::ca_commit::scan(&ctx);
                }
                if (commitment || revocation) && !identity {
                    super::revocation::republish_own(&ctx, &ctx.identity_ledger);
                }
                if identity {
                    resync();
                } else if revocation || by_ca {
                    super::revocation::refresh(&ctx);
                }
                let took = mycelium_core::sim_seam::mono_since(began);
                rest_ms = took.as_millis() as u64;
                #[cfg(test)]
                ctx.identity_ledger.watcher_busy_ns.fetch_add(took.as_nanos() as u64, Ordering::Relaxed);
            }
        });
    }

    /// Wait, at most `bound`, until every outbound frame this node has handed to the gossip path is on
    /// the wire or dropped — the node's outbound count (`mycelium_core::outbound`) at zero. Used once,
    /// by [`Self::shutdown_with_timeout`], after the sweep and before the shutdown signal (#611), so the
    /// sweep's tombstones are written to their sockets before the signal stops the writers.
    ///
    /// The count is raised before a frame is enqueued and lowered only once a writer has flushed it to
    /// its socket or dropped it, so it cannot read zero while a frame sits in a shard worker's hand, a
    /// writer's queue, a writer's connect or its write — the places queue emptiness could not see, which
    /// let the shutdown signal stop a writer holding the sweep's last tombstone (the shutdown-sweep flake,
    /// 2026-10-19). Delivery happens before `shutdown()` returns, so a process that exits right after it
    /// does not cut the write off. Bounded: a frame to a peer that is slow to connect or accept holds the
    /// wait for at most `bound`, and a frame dropped (backoff, a failed connect) releases it at once. The
    /// count covers frames other tasks send too (pings, anti-entropy replies); while the node is busy the
    /// wait can run to its bound. What it does not cover: a tombstone a task builds after the signal. No
    /// task re-asserts a swept key in between: the sweep runs after `soft_state_gate.close()`.
    async fn flush_outbound_before_shutdown(&self, bound: Duration) {
        let unsent = self.task_ctx.gossip_txs.unsent();
        // A deadline on the monotonic clock seam, not a count of sleeps: a loaded runtime oversleeps each
        // step, and counted steps would then wait well past `bound`.
        let started = mycelium_core::sim_seam::mono_now_ns();
        while unsent.get() != 0 && mycelium_core::sim_seam::mono_since(started) < bound {
            mycelium_core::sim_seam::sleep_ms("shutdown-flush", 2).await;
        }
        if unsent.get() != 0 {
            tracing::debug!("shutdown: {} outbound frame(s) not on the wire after {:?}", unsent.get(), bound);
        }
    }

    /// Signals all background tasks to stop and waits up to `timeout` for them to exit.
    ///
    /// Tasks that have not exited within the timeout are logged as warnings and abandoned. On a node with a consumer of a log group
    /// the wait until its claim is given back, 1.5 s at most and never more than half of `timeout`, is part of it.
    /// Passing `Duration::MAX` replicates the old unbounded-wait behaviour.
    ///
    /// The node's files are free when this returns, unless a write at the disk outlasts the wait for it (5 s for the
    /// knowledge heads and 5 s for the other journals, or `timeout` each if that is less; logged): every journal it opened itself is closed, those of an `[authority]` table too, and an agent may start over the same
    /// directory in this process while this one is still held. A journal you opened and attached is yours: it stays open until you drop it.
    pub async fn shutdown_with_timeout(&self, timeout: Duration) {
        // A test's loaded-runner plant (`test_util::hold_before_shutdown`), never in a build without `test-util`.
        #[cfg(all(feature = "sim", feature = "test-util"))]
        crate::test_util::before_shutdown().await;
        // This shutdown's place among the loops' recorded waits, before its own first recorded choice (#913, #1107). Nothing in a
        // shipped build, and no turn for another task while recording: only a replay waits here.
        mycelium_core::sim_seam::fence(mycelium_core::sim_seam::FENCE_BEGIN).await;
        // Close the soft-state gate before the sweep: from here no task re-asserts a key, and a
        // re-assert already under way finishes first — so each tombstone below is the newest write of
        // its key, and the flush delivers it rather than a re-assert landing in between (#627's
        // review: 20/20 shutdowns at a 5 ms interval).
        self.task_ctx.soft_state_gate.close();
        let my_load_prefix = format!("sys/load/{}/", self.node_id);
        // Each list of keys swept below is sorted before it is tombstoned: the store map iterates in its hasher's
        // order, which is per process, and the tombstones are sends through the channel seam — so in store order a
        // recording replayed by another process diverged at the sweep (adopter-surface Y2's replay, 2026-10-28).
        let mut load_keys: Vec<String> = self.kv_state.store.pin()
            .iter()
            .filter(|(k, v)| k.starts_with(&*my_load_prefix) && v.data.is_some())
            .map(|(k, _)| k.to_string())
            .collect();
        load_keys.sort_unstable();
        for key in load_keys {
            let _ = kv_delete(&self.task_ctx, Arc::from(key.as_str()));
        }
        // Post-360 row K2: this node's last word to the fleet tally — a heartbeat marked departed, its entries kept to
        // age out — rather than a withdrawal its peers would read as unknown coverage (#642's review, N3).
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::fleet_history::depart(&self.task_ctx);
        // Adopter-surface Y5: the exposure summary's last word, marked departed, beside it.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        super::exposure::depart(&self.task_ctx);
        #[cfg(test)]
        {
            let hook = TEST_BEFORE_SWEEP.pin().get(&self.node_id.to_string()).cloned();
            if let Some(hook) = hook { hook(self); }
        }
        // Retract our locality advertisement so peers stop using a stale entry
        // for topology-aware fan-out and quorum diversity.
        if !self.config.locality_path.is_empty() {
            let _ = kv_delete(&self.task_ctx, Arc::from(format!("cap/{}/locality/self", self.node_id).as_str()));
        }

        // Retract our capability/requirement/group-def advertisements so peers
        // do not see stale providers, requirers, or niche definitions. The
        // per-handle persist tasks already tombstone individual keys on drop,
        // but the agent may shut down before user handles are dropped — the
        // sweep here is a safety net.
        let cap_prefix            = format!("cap/{}/",             self.node_id);
        let req_prefix            = format!("req/{}/",             self.node_id);
        let req_load_prefix       = format!("sys/load/{}/req/",       self.node_id);
        let group_req_load_prefix = format!("sys/load/{}/group-req/", self.node_id);
        // The families keyed with this node's id *last* — a persistent service advert
        // (`svc/{kind}/{self}`), an MCP tool (`tools/{name}/{self}`), an emergent group's projection
        // (`gcap/{group}/{ns}/{name}/{self}`). Their own tasks tombstone them only when the shutdown
        // signal wakes them, after the flush below, so with a handle still live the tombstone never
        // left and peers kept routing to this node until the entry's TTL (#611's review; `gcap/` found
        // by enumerating every soft-state task). `cap-group/` stays out: see below.
        let own_suffix = format!("/{}", self.node_id);
        let mut agent_owned_keys: Vec<String> = self.kv_state.store.pin()
            .iter()
            .filter(|(k, v)| {
                v.data.is_some() && (
                    k.starts_with(&*cap_prefix) ||
                    k.starts_with(&*req_prefix) ||
                    k.starts_with(&*req_load_prefix) ||
                    k.starts_with(&*group_req_load_prefix) ||
                    ((k.starts_with("svc/") || k.starts_with("tools/") || k.starts_with("gcap/"))
                        && k.ends_with(&*own_suffix))
                )
            })
            .map(|(k, _)| k.to_string())
            .collect();
        agent_owned_keys.sort_unstable();
        for key in agent_owned_keys {
            let _ = kv_delete(&self.task_ctx, Arc::from(key.as_str()));
        }
        #[cfg(all(feature = "gateway", feature = "consensus"))]
        let timeout = timeout.saturating_sub(super::http::leave_log_groups(&self.task_ctx, timeout / 2).await);
        // `cap-group/{name}` is left: a definition is the fleet's, and the governors need it after its definer has gone.
        // Only a handle dropped while the node runs retracts one (`KeptKey`), and its tombstone is queued by now.
        let _ = self.state.compare_exchange(
            AgentState::Running as u8, AgentState::Stopped as u8,
            Ordering::AcqRel, Ordering::Acquire,
        );
        // Retractions queued above — the sweep's tombstones, and a soft-state task's own tombstone
        // when its handle dropped just before this shutdown — must reach the writers before the
        // shutdown signal stops them (#611, found by the co-op provisioning demo: a signed tombstone,
        // slower to build than the unsigned frame it replaced, lost that race every time, and peers
        // routed RPCs to a dead provider until its capability's TTL). Bounded; a node with nothing
        // queued pays one yield.
        self.flush_outbound_before_shutdown(Duration::from_millis(250)).await;
        // Before the signal, which closes the port: a node that is stopping answers no probe (`SwimHealth::stop`).
        self.task_ctx.swim_health.stop();
        // Before the signal: a shard the signal stops is then not counted as a loss by whoever finds it closed (#953's
        // review) — a clean shutdown raises none of #953's doors (a peer writer still counts what it holds at its stop, #867).
        mycelium_core::sim_seam::fence(mycelium_core::sim_seam::FENCE_STOP).await;
        self.task_ctx.gossip_txs.mark_stopping();
        let _ = self.shutdown_tx.send(true);
        // Signal all peer writer tasks to exit. They run as detached tasks and exit
        // via peer_shutdown or the global shutdown signal already sent above.
        {
            let guard = self.peer_writers.pin();
            let keys: Vec<crate::node_id::NodeId> = guard.iter()
                .map(|(k, v)| { let _ = v.peer_shutdown.send(true); k.clone() })
                .collect();
            for key in keys { guard.remove(&key); }
        }
        // …and every control lane (B1, M3). Their frames are counted in the outbound count like the data
        // writers', so the flush above already waited for them.
        self.task_ctx.control_lane.close_all();
        // Drain the JoinSet. Swap it out first so the std::sync::Mutex is not held
        // across any await point (clippy::await_holding_lock). `owned` lives in the
        // *outer* scope (the drain future only borrows it): if the timeout cancels the
        // drain, the undrained set is still here — so the warn counts the actual stuck
        // tasks, not the empty replacement set (M2 Run-28 finding: the count was
        // always wrong because the set died with the cancelled future).
        let mut owned = {
            let mut handles = self.task_handles_lock();
            let mut empty = tokio::task::JoinSet::new();
            std::mem::swap(&mut *handles, &mut empty);
            empty
        };
        let drain = async {
            while owned.join_next().await.is_some() {}
        };
        if time::timeout(timeout, drain).await.is_err() {
            warn!("shutdown: {} task(s) did not exit within {:?}; aborting", owned.len(), timeout);
            owned.abort_all();
        }
        // The WAL writer last, after every task that could append has exited: it takes its final
        // snapshot and releases the WAL's ownership lock, so an agent restarted over the same
        // directory in this process finds it free (realignment repairs R2). Before this nothing
        // stopped the writer at shutdown; it ran until the agent was dropped.
        if let Some(wal) = self.task_ctx.wal.get()
            && time::timeout(timeout, wal.shutdown()).await.is_err()
        {
            warn!("shutdown: the WAL writer did not exit within {:?}", timeout);
        }
        // The SWIM port is free when this returns, so an application may start the node again in this process: a probe made for
        // another member runs in a task of its own, told to end above, and holds the socket until it has.
        if let Some(socket) = self.swim_socket.get().filter(|s| s.strong_count() > 0) {
            // Read only when there is something to wait for: a recorded run that held no probe has no such reading.
            let since = mycelium_core::sim_seam::mono_now_ns();
            while socket.strong_count() > 0 && mycelium_core::sim_seam::mono_since(since) < timeout.min(Duration::from_secs(1)) {
                mycelium_core::sim_seam::sleep_ms("shutdown/swim-port", 1).await;
            }
        }
        // Post-360 plan row Q: release the revocation journal, so an agent restarted over the same
        // directory in this process can own it.
        #[cfg_attr(not(feature = "tls"), allow(unused_mut))]
        let mut journals: Vec<Arc<super::journal::Journal>> = Vec::new();
        #[cfg(feature = "tls")]
        journals.extend([self.task_ctx.identity_ledger.close_journal(), self.task_ctx.client_certs.close_journal()].into_iter().flatten());
        #[cfg(feature = "tls")]
        if let Some(stamps) = self.task_ctx.identity_ledger.signed_stamps.swap(None) {
            stamps.close();
        }
        // Critique plan row CR2: and the grant-use journal; identity-and-lifecycle I7-S, PR 2: and the grant-decision
        // journal.
        #[cfg(all(feature = "gateway", feature = "tls"))]
        journals.extend([self.task_ctx.grant_uses.close_journal(), self.task_ctx.grant_decisions_spent.close_journal(), self.task_ctx.call_issuer.journal.close()].into_iter().flatten());
        // And what this node opened for itself and keeps in reach of whoever has the agent: the two journals of an `[authority]` table,
        // and the one of its own knowledge heads. Closed under that handle, which answers as closed from here on. A journal the
        // application opened and attached is the application's, which may have it on another node too: it is left alone.
        // Last writes: a refusal's record, which nobody waits for, is in the queue with a share in the lock, so the wait below is for
        // it too. A door whose request outlived the drain gets `Closed` from here on, and a strict profile refuses its call.
        #[cfg_attr(not(feature = "compliance"), allow(unused_mut))]
        let mut closed: Vec<super::journal::Owned> = Vec::new();
        #[cfg(feature = "compliance")]
        {
            if self.task_ctx.declared_attached.load(Ordering::Acquire) {
                closed.extend(self.task_ctx.evidence_journal.get().and_then(|j| j.close()));
                closed.extend(self.task_ctx.execution_authority.get().and_then(|a| a.close_durable_epochs()));
            }
            tokio::select! {
                biased; // free at once but for an append under way, and then nothing waits
                lock = self.own_heads.close() => closed.extend(lock),
                () = mycelium_core::sim_seam::sleep_ms("shutdown/knowledge-heads", timeout.min(Duration::from_secs(5)).as_millis() as u64) =>
                    warn!("shutdown: a knowledge head is still being written; its journal stays owned until this agent is dropped"),
            }
        }
        // #1069: an append still in flight (the revocation fold's anchor appends, a client certificate's publish) holds
        // its own handle, and the journal's lock goes only with the last one — waited for, bounded, so a new agent
        // over the same directory in this process is not refused the journal.
        if !(journals.is_empty() && closed.is_empty()) && !released_within(None, journals, closed, "shutdown/journal-release", timeout.min(Duration::from_secs(5))).await {
            warn!("shutdown: a journal append still in flight did not settle within {:?}; its file stays owned until it does", timeout.min(Duration::from_secs(5)));
        }
    }

    /// Signals all background tasks to stop and waits for them to exit.
    /// Uses a 5-second timeout; tasks that do not exit are aborted and logged.
    pub async fn shutdown(&self) {
        self.shutdown_with_timeout(Duration::from_secs(5)).await;
    }
}

/// Validate one node's identity from its live records and merge what verifies (the sealed record
/// first, then the legacy pair — `helpers::resolve_identity_record`). Absent or tombstoned records
/// contribute nothing and **remove nothing**: keys accumulate, and leave only by membership removal.
#[cfg(feature = "tls")]
#[allow(clippy::too_many_arguments)]
fn identity_resync(
    peer_keys: &papaya::HashMap<crate::node_id::NodeId, Vec<[u8; 32]>>,
    anchor_keys: &papaya::HashMap<crate::node_id::NodeId, std::collections::HashSet<[u8; 32]>>,
    revoked: &mycelium_core::removal::KeyStanding,
    conflicts: &std::sync::atomic::AtomicU64,
    node_id: &crate::node_id::NodeId,
    bare: Option<Bytes>,
    sealed: Option<Bytes>,
    legacy_proof: Option<Bytes>,
    require_proofs: bool,
) {
    let bare = bare.unwrap_or_default();
    let (history, proof) = super::helpers::resolve_identity_record(
        sealed.as_deref(), &bare, legacy_proof.as_deref(), require_proofs);
    let keys = super::helpers::parse_identity_keys(history);
    if !keys.is_empty() {
        super::helpers::validate_and_merge_identity_with_revocations(peer_keys, anchor_keys, revoked, conflicts, node_id, history, &keys, proof, require_proofs);
    }
}

/// **What this node's own files hold with a stamp that no peer would take** ([`Hlc::admit`](mycelium_core::hlc::Hlc::admit)): written while its
/// clock ran ahead, or its clock is behind now. Under that stamp an entry would stand over the node's later writes for as long as the clock was ahead. It is not
/// thrown away: a write that was confirmed stays, an acceptor keeps what it promised, a log keeps its records. **It is dated again**, as of this start, in the
/// order of the old stamps.
pub(super) struct FromAhead {
    past_ms: Option<u64>,
    /// By key, the one that the old stamps say is the newest.
    held: std::collections::HashMap<Arc<str>, crate::framing::SyncEntry>,
    /// The newest stamp of the rest.
    newest: u64,
}

impl FromAhead {
    pub(super) fn new(past_ms: Option<u64>) -> Self {
        Self { past_ms, held: std::collections::HashMap::new(), newest: 0 }
    }

    /// The entry, if it is to be applied as it stands.
    pub(super) fn keep(&mut self, entry: crate::framing::SyncEntry) -> Option<crate::framing::SyncEntry> {
        if !self.past_ms.is_some_and(|ms| mycelium_core::hlc::beyond_drift_bound(entry.timestamp, ms)) {
            self.newest = self.newest.max(entry.timestamp);
            return Some(entry);
        }
        let newer = self.held.get(&entry.key).is_none_or(|held| mycelium_core::persistence::sync_entry_wins(&entry, held));
        if newer { self.held.insert(Arc::clone(&entry.key), entry); }
        None
    }

    pub(super) fn date_again(self, ctx: &super::TaskCtx, intern_keys: bool, intern_max: usize) {
        let (Some(past_ms), false) = (self.past_ms, self.held.is_empty()) else { return };
        let count = self.held.len();
        let furthest = self.held.values().map(|e| mycelium_core::hlc::physical_ms(e.timestamp)).max().unwrap_or(past_ms);
        let mut held: Vec<_> = self.held.into_values().collect();
        held.sort_unstable_by(|a, b| (a.timestamp, &a.key).cmp(&(b.timestamp, &b.key)));
        for entry in held {
            let key = if intern_keys { intern_key(entry.key, intern_max) } else { entry.key };
            // Above what the files hold of the key beside it, which can itself be a little ahead of the clock.
            let beside = ctx.kv_state.store.pin().get(key.as_ref()).map_or(0, |e| e.timestamp.saturating_add(1));
            let stamp = ctx.hlc.tick().max(beside);
            let update = crate::framing::make_gossip_update_stamped(&ctx.node_id, 1, key, entry.value, entry.is_tombstone, stamp);
            let _ = crate::store::apply_and_notify_uncapped(&ctx.kv_state, &update);
        }
        ctx.hlc.date_again_past(past_ms);
        ctx.transport_bounds.kv_dated_again.fetch_add(count as u64, std::sync::atomic::Ordering::Relaxed);
        tracing::error!(
            count, ahead_ms = furthest.saturating_sub(past_ms),
            "persistence: entries on this node's disk are dated further ahead of its clock than any peer takes. Its clock ran ahead when it wrote them, or is \
             behind now (check NTP). They are kept and dated as of this start, so that later writes win over them"
        );
    }
}

/// Withdraws a live `key` (this node's own `cap/{self}/locality/self`, on a node with no locality configured) with a
/// tombstone stamped **after** the record held: the record's stamp is observed into the clock first, and the tombstone
/// takes the later of the clock's next stamp and the record's plus one. A record from this node's previous run can
/// carry a stamp ahead of the new run's clock (a restart without persistence starts from the wall clock), and a
/// tombstone at the clock alone would then lose under last-writer-wins. Applied, queued to the WAL, gossiped. A no-op
/// when nothing live is held — so this node's own tombstone, which notifies the watcher again, ends the loop.
pub(crate) fn withdraw_own_locality(ctx: &super::TaskCtx, key: &Arc<str>) {
    let Some(held) = ctx.kv_state.store.pin().get(key.as_ref()).and_then(|e| e.data.as_ref().map(|_| e.timestamp)) else {
        return;
    };
    ctx.hlc.observe(held);
    let stamp = ctx.hlc.tick().max(held.saturating_add(1));
    withdraw_locality_at(ctx, key, stamp);
}

/// The tombstone of [`withdraw_own_locality`], at `stamp`; the test seam. Counted (`locality_withdrawals`) and logged
/// only when the store reports it **applied**: a higher-stamped copy that landed between the read and the write keeps
/// the key under last-writer-wins, and that copy's own arrival wakes the watcher, which withdraws it in turn. Logged at
/// most once per 10 s per process, so a peer that keeps writing this node's locality key cannot flood the log (the
/// capauthz warning's rate, #971). Queued to the WAL and gossiped either way, as before.
pub(crate) fn withdraw_locality_at(ctx: &super::TaskCtx, key: &Arc<str>, stamp: u64) {
    let update = crate::framing::make_gossip_update_stamped(&ctx.node_id, ctx.default_ttl, Arc::clone(key), Bytes::new(), true, stamp);
    let applied = mycelium_core::store::apply_and_notify_reporting(&ctx.kv_state, &update);
    if applied == mycelium_core::receipt::LocalApplication::Applied {
        use std::sync::atomic::Ordering::Relaxed;
        let total = ctx.locality_withdrawals.fetch_add(1, Relaxed) + 1;
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_locality_withdrawals_total").increment(1);
        static LAST_LOG_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let now = mycelium_core::sim_seam::wall_now_ms();
        let last = LAST_LOG_MS.load(Relaxed);
        if now.saturating_sub(last) >= 10_000 && LAST_LOG_MS.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
            tracing::info!(%key, total, "no locality configured: withdrew this node's earlier locality \
                                         (counted on locality_withdrawals; further messages for 10 s suppressed)");
        }
    }
    mycelium_core::ops::count_local_write(true);
    if let Some(wal) = ctx.wal.get() {
        wal.append_try(crate::framing::sync_entry_from(&update));
    }
    crate::framing::dispatch_gossip_try_send(
        &ctx.gossip_txs, crate::framing::local_kv_wire_msg(ctx, update),
        ctx.node_id.id_hash(), crate::framing::ForwardHint::All, &ctx.kv_state.dropped_frames,
    );
}

#[cfg(test)]
mod er37_tests {
    use crate::{GossipAgent, GossipConfig, NodeId};

    /// **ER37 (R8-07): `start()` refuses a SWIM gossip budget below two, by name** — a config built in code reaches
    /// `validate()` only through `start()`'s preflight (the file and environment doors are pinned in
    /// `mycelium_core::config`). Seen failing first: the node started.
    #[tokio::test]
    async fn start_refuses_fewer_than_two_swim_gossip_updates() {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = crate::test_util::alloc_port();
        cfg.swim_gossip_updates = 1;
        let id = NodeId::new("127.0.0.1", cfg.bind_port).unwrap();
        let agent = GossipAgent::new(id, cfg);
        let e = agent.start().await.err().map(|e| e.to_string()).unwrap_or_else(|| "started".into());
        agent.shutdown().await;
        assert!(e.contains("swim_gossip_updates") && e.contains("at least 2"), "{e}");
    }
}
