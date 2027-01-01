//! The federation client — the transport's consumer side (item 2 PR 8).
//!
//! A [`FederationClient`] is one domain's view of one partner: the link state PR 6 defined
//! ([`PartnerLink`]), the gateway slots PR 5 defined ([`GatewayPool`]), and the catalogue
//! observations PR 3 defined ([`RemoteResolver`]), driven by real HTTP. It makes no decision those
//! modules do not already make; it sequences them, and it is the place where a transport failure
//! becomes one of their outcomes rather than an error string.
//!
//! # The sequence a call goes through
//!
//! 1. `link.admit()` — the link is `Ready`, not `Down`, not `Refreshing`, not revoked. Fails with
//!    no HTTP.
//! 2. `resolver.resolve(partner, export)` — a fresh observation says the partner exports it to us.
//!    Fails with no HTTP.
//! 3. `pool.admit(partner)` — a gateway with a free slot for this partner. Fails with no HTTP.
//! 4. The HTTP call, with a credential minted for *this export* and *this lifetime*.
//! 5. The slot is released; a silent gateway goes through [`on_gateway_silent`], which is where
//!    repeatability decides whether another gateway may be tried.
//!
//! Steps 1–3 and step 5 each hold the client's one lock for microseconds; step 4 holds nothing.
//! The lock is never held across the await.
//!
//! # What "connected" means
//!
//! [`FederationClient::connect`] fetches the catalogue. On success the link goes `Refreshing` →
//! `Ready` in one step, because the fetch *is* the refresh; on a transport failure it goes `Down`.
//! Reconnected is not ready: a client that lost its link must `connect` again before a call is
//! admitted, and the catalogue it gets may differ from the one it had.

use super::call::FederatedCaller;
use super::catalog::{CatalogObservation, RemoteResolver, ResolveFailure};
use super::edge::{now_ms, CatalogRefusal, CatalogReply, PresentedCall, CATALOG_EXPORT, CATALOG_PATH, HEADER_FEDERATED_CALL};
use super::gateway::{on_gateway_silent, CallOutcome, GatewayPool, Repeatability};
use super::session::{LinkRefusal, LinkState, PartnerLink};
use super::{DomainId, PartnerKeys, PartnerTrust, TrustBundle};
use mycelium_core::sig::{KeyRefused, PublicKey, SecretKey, Suite};
use std::sync::Mutex;
use std::time::Duration;

/// One of the partner's gateways: the id the pool meters slots by, and where it answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayEndpoint {
    pub id: String,
    /// `http://host:port` or `https://host:port`, no trailing slash.
    pub base_url: String,
}

/// Why a federated call did not complete. Every variant is one the contract already names;
/// `Transport` is the one this module adds, for a reply that was received but could not be read.
///
/// `#[non_exhaustive]` as of the release that added `Tls`. A new refusal here is a refusal that already existed and was
/// being reported as something less precise — `Tls` was exactly that — so the honest expectation is
/// that more will arrive, and a `_` arm now means the next one is not a breaking change. The arm
/// should **fail closed**: an unrecognised refusal is *the call did not happen for a reason this
/// code does not know*, never *the call is fine*.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClientError {
    /// Refused locally, before any byte was sent: the link is not ready.
    Link(LinkRefusal),
    /// Refused locally, before any byte was sent: the export is not in a fresh catalogue.
    Resolve(ResolveFailure),
    /// A pool or delivery outcome: no capacity, or delivery unknown after a silent gateway.
    Outcome(CallOutcome),
    /// The partner's gateway answered and refused, before anything ran: the auth layer's status, or the JSON-RPC error.
    Refused { status: u16, code: Option<i64>, message: String },
    /// The partner's gateway answered, and **the call may have run**: it says that it does not know, its answer is none
    /// this version knows to be a refusal, or it refused after an earlier
    /// gateway had gone silent. As little a negative as [`CallOutcome::DeliveryUnknown`].
    OutcomeUnknown { status: u16, code: Option<i64>, message: String, attempted_via: Vec<String> },
    /// A reply arrived but was not the shape of an A2A task.
    Transport { message: String, attempted_via: Vec<String> },
    /// The catalogue arrived but is not one this client will rely on: unsigned, forged, from
    /// another time, for another domain, or filtered for someone else (item 2 PR 10a).
    Catalogue(CatalogRefusal),
    /// The transport was refused before any request crossed it (item 2 row 11).
    ///
    /// **Not a [`CallOutcome::DeliveryUnknown`].** That distinction is the reason this variant
    /// exists rather than reusing the silent-gateway path: `DeliveryUnknown` means *it may have
    /// run*, which for a non-repeatable call is a permanent stain — the caller may never retry. A
    /// TLS refusal means the handshake did not complete, so the partner received no request and the
    /// call is safe to retry once the endpoint or the pin is fixed.
    Tls(TlsRefusal),
    /// The principal offered for this call cannot be carried in a credential (item 2 row 11).
    ///
    /// Refused locally, before any byte was sent. It exists because [`FederationClient::call_as`]
    /// takes the principal from its caller rather than from this client's configuration, and a
    /// principal that cannot survive the header is one the partner would refuse *after* the call
    /// crossed: `PresentedCall::from_header_value` requires ASCII **content**, and
    /// `to_header_value` re-emits a non-ASCII character unescaped, so such a credential is one we
    /// could mint and neither side could re-parse. Refusing here keeps the accept-set and the
    /// emit-set the same on our side too.
    Principal(String),
    /// Refused locally, before any byte was sent: the node's outbound allow-list
    /// (`egress.allow_hosts`) does not permit this endpoint's host (`report.egress`, plan §8).
    /// Nothing was sent to this endpoint. `attempted_via` names the gateways tried, in order, this one last: with more than
    /// one, an earlier one went silent and may have run the call.
    Egress { gateway: String, base_url: String, attempted_via: Vec<String> },
}

/// Why the transport was refused before it carried anything. See [`ClientError::Tls`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TlsRefusal {
    /// The endpoint completed no handshake this client would accept: it presented a certificate
    /// whose `SubjectPublicKeyInfo` is not pinned for this partner.
    ///
    /// Either the partner rotated its TLS key without publishing the new pin, or the endpoint is
    /// not the partner. Both are an operator's decision, not something to retry around.
    /// `presented` is the digest that arrived, lower-case hex, so it can be compared against a
    /// bundle by eye — it is *not* a value to paste in without asking the partner first.
    ///
    /// `attempted_via` names the gateways tried, in order, this one last: with more than one, an earlier one went silent and
    /// may have run the call.
    PinMismatch { gateway: String, presented: Option<String>, attempted_via: Vec<String> },
    /// Pins are configured and this endpoint's URL is not `https://`, so nothing would be encrypted
    /// and no certificate would be presented to check. Refused with no connection attempted.
    PlaintextEndpoint { gateway: String, base_url: String },
}

impl std::fmt::Display for TlsRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PinMismatch { gateway, presented, .. } => match presented {
                Some(p) => write!(f, "gateway {gateway} presented an unpinned key (spki sha256 {p})"),
                None => write!(f, "gateway {gateway} presented an unpinned key"),
            },
            Self::PlaintextEndpoint { gateway, base_url } => {
                write!(f, "gateway {gateway} is pinned but its endpoint {base_url} is not https")
            }
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Link(r) => write!(f, "link: {r:?}"),
            Self::Resolve(r) => write!(f, "resolve: {r:?}"),
            Self::Outcome(o) => write!(f, "outcome: {o:?}"),
            Self::Refused { status, code, message } => write!(f, "refused ({status}, {code:?}): {message}"),
            Self::OutcomeUnknown { status, code, message, attempted_via } => {
                write!(f, "outcome unknown ({status}, {code:?}): {message} (tried: {})", attempted_via.join(", "))
            }
            Self::Transport { message, .. } => write!(f, "transport: {message}"),
            Self::Catalogue(r) => write!(f, "catalogue: {r}"),
            Self::Tls(r) => write!(f, "tls: {r}"),
            Self::Principal(why) => write!(f, "principal: {why}"),
            Self::Egress { gateway, base_url, .. } => write!(f, "egress: the allow-list does not permit {gateway} at {base_url}"),
        }
    }
}

impl std::error::Error for ClientError {}

/// Find a pin mismatch inside a transport error, if that is what it was.
///
/// The refusal is raised deep inside rustls and arrives wrapped by hyper and reqwest, so it is
/// recovered by **walking the error graph and downcasting** rather than by matching on a message —
/// a string match would be a gate that silently stops working the next time any layer rewords
/// itself. Returning `None` costs only precision: the caller then reports the failure as a silent
/// gateway, which is the conservative reading.
///
/// `source()` alone is not enough, and that is not a guess — it is what the wrapping actually does:
///
/// ```text
/// reqwest::Error → hyper_util Error → io::Error(Custom) → io::Error(Custom) → rustls::Error
///                                     ^ source() stops here
/// ```
///
/// `io::Error` does not report a custom payload through `source()`; it exposes it through
/// `get_ref()`, and here there are **two** such layers nested. So both edges are followed. The
/// depth bound is not defending against anything in particular — the chain is four deep — it is
/// there so a future wrapper that made the graph cyclic could not hang a caller's request path.
fn pin_mismatch(err: &(dyn std::error::Error + 'static)) -> Option<crate::federation::pinning::PinMismatch> {
    use crate::federation::pinning::PinMismatch;
    let mut pending: Vec<&(dyn std::error::Error + 'static)> = vec![err];
    for _ in 0..16 {
        let Some(e) = pending.pop() else { break };
        if let Some(m) = e.downcast_ref::<PinMismatch>() {
            return Some(m.clone());
        }
        // rustls does not expose the wrapped error through `source()` either, so the one variant
        // that can carry ours is opened by hand.
        if let Some(rustls::Error::InvalidCertificate(rustls::CertificateError::Other(other))) =
            e.downcast_ref::<rustls::Error>()
        {
            let inner: &(dyn std::error::Error + 'static) = &*other.0;
            if let Some(m) = inner.downcast_ref::<PinMismatch>() {
                return Some(m.clone());
            }
        }
        if let Some(inner) = e.downcast_ref::<std::io::Error>().and_then(|io| io.get_ref()) {
            pending.push(inner);
        }
        if let Some(src) = e.source() {
            pending.push(src);
        }
    }
    None
}

struct ClientState {
    link: PartnerLink,
    pool: GatewayPool,
    resolver: RemoteResolver,
    last_catalogue: Option<Vec<String>>,
    /// The highest policy revision accepted from this partner. `DomainPolicy::revision` is
    /// documented as monotonic; this is what makes that rule true of a *consumer* rather than only
    /// of the producer. See [`CatalogRefusal::StaleRevision`].
    ///
    /// Set only past the signature: a revision anybody could write would let one reply refuse every later one.
    highest_revision: Option<u64>,
}

/// One domain's client for one partner. See the module docs for the sequence.
pub struct FederationClient {
    origin: DomainId,
    principal: String,
    signing_key: SecretKey,
    partner: DomainId,
    /// The partner's entry, its keys read once. A catalogue is relied on only if it verifies under a key the entry
    /// accepts now: [`TrustBundle::acceptable_keys`], the rule for a call.
    trust: PartnerKeys,
    /// How far a catalogue's date may be from this client's clock ([`Self::with_clock_tolerance`]).
    clock_tolerance: Duration,
    endpoints: Vec<GatewayEndpoint>,
    credential_lifetime: Duration,
    /// The transport anchor (item 2 row 11). Empty: no pinning, and `http://` endpoints are read by
    /// anyone on the path. Non-empty: only an endpoint holding one of these keys is talked to.
    ///
    /// The partner entry's, set once. Held here rather than only inside `http` because [`Self::with_timeouts`] builds
    /// that anew, and a setting that lives only in the built object is one the next builder call drops.
    tls_pins: Vec<[u8; 32]>,
    http: reqwest::Client,
    /// The outbound allow-list this client is held to (`report.egress`, plan §8). Unset: allow all
    /// — the agent sets its own policy on a client it is handed ([`Self::set_egress`]), and a client
    /// used outside an agent should be built [`Self::with_egress`]. Set once: a client built with its
    /// own policy keeps it. A once-cell, not a lock.
    egress: std::sync::OnceLock<crate::config::EgressPolicy>,
    /// Lock-order row 39: leaf, µs, never held across the HTTP await (two critical sections
    /// around it, by construction of `call`).
    state: Mutex<ClientState>,
    /// The `issued_at_ms` of the last credential this client minted, so the next is strictly later
    /// (the edge refuses a second presentation of the same signed bytes as a replay).
    last_issued_ms: std::sync::atomic::AtomicU64,
    /// Catalogues refused, whatever the [`CatalogRefusal`]. Summed over the clients on `GET /stats`,
    /// `federation_catalogues_refused`.
    catalogues_refused: std::sync::atomic::AtomicU64,
}

/// Why there is no [`FederationClient`] for the partner entry given.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PartnerRefused {
    /// The entry's key is no usable public key.
    KeyUnusable {
        /// The partner the key was given for.
        partner: DomainId,
        /// What is wrong with the key.
        why: KeyRefused,
    },
    /// The entry holds this domain's own public key as the partner's.
    OwnKey {
        /// The partner the key was given for.
        partner: DomainId,
    },
    /// The entry is revoked.
    Revoked {
        /// The partner.
        partner: DomainId,
    },
}

impl std::fmt::Display for PartnerRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::KeyUnusable { partner, why } => write!(
                f,
                "no federation client for {:?}: {why}. This may be the private half, which is also 32 bytes and must never \
                 be sent. Ask that partner for the public half of its federation signing key",
                partner.as_str()
            ),
            Self::OwnKey { partner } => write!(
                f,
                "no federation client for {:?}: the key given for it is this domain's own public key. Ask that partner for \
                 the public half of its federation signing key",
                partner.as_str()
            ),
            Self::Revoked { partner } => write!(f, "no federation client for {:?}: its trust entry is revoked", partner.as_str()),
        }
    }
}

impl std::error::Error for PartnerRefused {}

/// The bytes of one `tasks/send` for `export`, **serialised once**: the digest has to be over the
/// bytes that actually go on the wire, so the body is encoded here and those same bytes are both
/// signed over and sent. Handing a `Value` to `.json()` would re-encode it, and the receiver would
/// then be comparing our digest against a different serialisation of the same JSON — which is how a
/// binding becomes a source of false refusals instead of a guarantee.
///
/// The JSON-RPC `id` is a fresh draw from the seam's `nonce` stream, never a constant: the body is
/// bound into the credential, so two calls with the same principal, export and text inside one
/// millisecond — from one client, or from two gateways of one domain each holding a client —
/// still bind two bodies, and the partner's replay guard serves both. A fixed `id` made them one
/// credential, the second refused as a replay (#696's review).
pub(crate) fn request_body(export: &str, text: &str) -> Vec<u8> {
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": mycelium_core::sim_seam::rng_u64_from("nonce", 1), "method": "tasks/send",
        "params": {
            "skillId": export,
            "message": { "role": "user", "parts": [{ "type": "text", "text": text }] },
        },
    });
    serde_json::to_vec(&body).expect("a request we constructed serialises")
}

/// How long a single attempt may take before the gateway counts as silent.
///
/// **This is a contract obligation, not a tuning knob.** PR 5 says a silent gateway yields
/// `DeliveryUnknown` — and a client that waits forever cannot deliver that verdict. A partner whose
/// network is *blackholed* rather than refusing (the interface is gone but a default route remains,
/// which is what a real severance looks like) never sends a TCP reset, so without a bound the
/// connect simply hangs. Found by the two-mesh Docker suite (item 2 PR 10b): with the edge network
/// disconnected, calls through a gateway with no pooled connection hung instead of being refused.
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// The whole-request bound, for a partner that accepts a connection and then stops talking.
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

fn http_client(connect: Duration, request: Duration, tls_pins: &[[u8; 32]]) -> reqwest::Client {
    // No redirect, ever (realignment repairs R3): the credential travels in
    // `x-mycelium-federation-call`, which reqwest does not strip on a cross-host hop, so following
    // one would hand it to whatever host the partner's gateway named.
    let builder = crate::agent::egress_client::without_redirects().connect_timeout(connect).timeout(request);
    let builder = if tls_pins.is_empty() {
        builder
    } else {
        builder.use_preconfigured_tls(super::pinning::pinned_client_config(tls_pins.to_vec()))
    };
    builder
        .build()
        // A builder failure here is a TLS-backend problem, not a per-call condition; the default
        // client is still better than refusing to construct the whole client.
        //
        // **Except when pins were asked for.** Falling back to a default client would silently
        // discard the pinning and dial the partner with the ordinary Web-PKI verifier — the one
        // shape of failure this whole module exists to refuse. A client that cannot honour its pins
        // must not be a client that quietly does not.
        .unwrap_or_else(|e| {
            assert!(tls_pins.is_empty(), "a pinned TLS client could not be built, and falling back would drop the pinning: {e}");
            crate::agent::egress_client::build_or_none(crate::agent::egress_client::without_redirects())
        })
}

impl FederationClient {
    /// `slots_per_partner` is the fixed per-gateway quota (PR 5); `freshness` is how long a
    /// catalogue observation may be relied on (PR 3). `partner` is its entry, as a [`TrustBundle`] holds one:
    ///
    /// - `domain` is the name the partner's edge was given: every credential this client mints is made for it, and no
    ///   other domain accepts one.
    /// - `key` is the public half of that domain's signing key: only a catalogue it signed is relied on, so without a
    ///   usable one there is no client. `retiring` is accepted beside it until its deadline, so a partner can change keys.
    /// - `tls_spki_sha256` are the pins. With any, the partner's certificate is trusted **only** if its
    ///   `SubjectPublicKeyInfo` hashes to one of them, no certificate authority is consulted, and an `http://` endpoint is
    ///   refused ([`TlsRefusal::PlaintextEndpoint`]). With none there is no pinning. Nothing changes them after this. See
    ///   [`crate::federation::pinning`] for what a completed handshake proves and how to compute the value.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        origin: DomainId,
        principal: impl Into<String>,
        signing_key: ed25519_dalek::SigningKey,
        partner: PartnerTrust,
        endpoints: Vec<GatewayEndpoint>,
        slots_per_partner: usize,
        freshness: Duration,
    ) -> Result<Self, PartnerRefused> {
        let (entry, partner) = (partner.clone(), partner.domain);
        if entry.revoked {
            return Err(PartnerRefused::Revoked { partner });
        }
        let ours = signing_key.verifying_key().to_bytes();
        if entry.key == ours || entry.retiring.is_some_and(|(old, _)| old == ours) {
            return Err(PartnerRefused::OwnKey { partner });
        }
        if let Err(why) = PublicKey::from_bytes(Suite::Ed25519, &entry.key) {
            return Err(PartnerRefused::KeyUnusable { partner, why });
        }
        let tls_pins = entry.tls_spki_sha256.clone();
        let pool = GatewayPool::new(endpoints.iter().map(|e| e.id.clone()), slots_per_partner);
        Ok(Self {
            origin,
            principal: principal.into(),
            signing_key: SecretKey::ed25519(&signing_key),
            partner: partner.clone(),
            trust: PartnerKeys::read(TrustBundle { partners: vec![entry] }),
            clock_tolerance: super::call::DEFAULT_SKEW_TOLERANCE,
            endpoints,
            credential_lifetime: Duration::from_secs(60),
            http: http_client(DEFAULT_CONNECT_TIMEOUT, DEFAULT_REQUEST_TIMEOUT, &tls_pins),
            tls_pins,
            egress: std::sync::OnceLock::new(),
            state: Mutex::new(ClientState {
                link: PartnerLink::new(partner),
                pool,
                resolver: RemoteResolver::new(freshness),
                last_catalogue: None,
                highest_revision: None,
            }),
            last_issued_ms: std::sync::atomic::AtomicU64::new(0),
            catalogues_refused: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Hold this client to an outbound allow-list: an endpoint whose host it does not permit is
    /// refused **before any byte is sent** ([`ClientError::Egress`]). Set once.
    pub fn with_egress(self, policy: impl Into<crate::config::EgressPolicy>) -> Self {
        self.set_egress(policy.into());
        self
    }

    /// [`Self::with_egress`] on a shared client — what the agent does to the clients it is handed
    /// (`with_federation_clients`), so the node's policy reaches a client built without one. A
    /// client that already carries a policy keeps it; the call then returns `false`.
    pub fn set_egress(&self, policy: crate::config::EgressPolicy) -> bool {
        self.egress.set(policy).is_ok()
    }

    /// Does the policy this client is held to permit `base_url`? No policy ⇒ allow all.
    fn egress_permits(&self, base_url: &str) -> bool {
        self.egress.get().is_none_or(|p| p.permits_url(base_url))
    }

    /// How long a minted credential is valid for (60 s unless set). Must be within the partner's
    /// `CallPolicy::max_lifetime` or every call is refused `LifetimeTooLong`.
    pub fn with_credential_lifetime(mut self, lifetime: Duration) -> Self {
        self.credential_lifetime = lifetime;
        self
    }

    /// How far a partner's catalogue may be dated from this client's clock: before it asked, or after the answer came.
    /// 30 s unless set. The partner's edge has a tolerance of its own for this client's credentials
    /// ([`CallPolicy::skew_tolerance`](super::call::CallPolicy::skew_tolerance)); where one side raises its own because a clock
    /// cannot be kept, the other must too. An earlier signed catalogue can be served again within it.
    pub fn with_clock_tolerance(mut self, tolerance: Duration) -> Self {
        self.clock_tolerance = tolerance;
        self
    }

    /// Bound how long one attempt may take before the gateway counts as silent (defaults: 5 s to
    /// connect, 30 s in total). The bound is a contract obligation rather than a tuning knob: a
    /// blackholed partner never refuses, and an unbounded wait cannot produce the `DeliveryUnknown`
    /// the contract promises.
    pub fn with_timeouts(mut self, connect: Duration, request: Duration) -> Self {
        self.http = http_client(connect, request, &self.tls_pins);
        self
    }

    /// The first endpoint that pinning cannot protect: pins are configured and the URL is
    /// plaintext, so the transport would carry the call in the clear and no certificate would ever
    /// be presented to check.
    ///
    /// Refused rather than downgraded. An operator who configured a pin has stated what they want;
    /// silently dialling `http://` would give them the ceremony of pinning and none of the
    /// confidentiality, which is worse than not offering it.
    fn insecure_endpoint(&self) -> Option<&GatewayEndpoint> {
        if self.tls_pins.is_empty() {
            return None;
        }
        self.endpoints.iter().find(|e| !e.base_url.starts_with("https://"))
    }

    pub fn partner(&self) -> &DomainId {
        &self.partner
    }

    /// Whether this client dials its partner only over TLS terminated by a pinned key
    /// (its entry's `tls_spki_sha256`) — what the guarantee `fed.pinned` reads (adopter-surface Y7).
    pub fn tls_pinned(&self) -> bool {
        !self.tls_pins.is_empty()
    }

    /// How many catalogues this client refused since it was made, whatever the [`CatalogRefusal`].
    pub fn catalogues_refused(&self) -> u64 {
        self.catalogues_refused.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Refuse a gateway's catalogue: counted, and logged, since another gateway's may be relied on instead.
    fn refuse_catalogue(&self, gateway: &str, why: CatalogRefusal) -> ClientError {
        self.catalogues_refused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        tracing::warn!(partner = %self.partner, gateway, %why, "federation: a gateway's catalogue was refused");
        ClientError::Catalogue(why)
    }

    /// Whether the outbound allow-list this client is held to is non-empty and permits every one of
    /// its partner's endpoints — what `fed.partner_egress` reads (Y7). `Err` names what is missing.
    pub(crate) fn egress_names_every_endpoint(&self) -> Result<(), &'static str> {
        match self.egress.get() {
            Some(p) if !p.allow_hosts.is_empty() => {
                if self.endpoints.iter().all(|e| p.permits_url(&e.base_url)) {
                    Ok(())
                } else {
                    Err("every partner endpoint's host on `egress.allow_hosts` (a call to one it omits is refused before it is sent)")
                }
            }
            _ => Err("`egress.allow_hosts` naming the partner's endpoints (empty allows every host, partners included)"),
        }
    }

    pub fn link_state(&self) -> LinkState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).link.state()
    }

    /// The exports the last successful `connect` was granted, or `None` before one (and after a
    /// `disconnect`, which forgets discovery). A remembered list, not a fresh one: whether an
    /// export may be *called* is the resolver's freshness rule at call time, not this.
    pub fn last_catalogue(&self) -> Option<Vec<String>> {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).last_catalogue.clone()
    }

    /// Mint a credential for `export` **naming `principal`**, binding `body` when there is one.
    ///
    /// `None` is for a request that carries no payload — the catalogue `GET`. There is nothing to
    /// bind there, and the reply is separately signed, so the field is honestly absent rather than
    /// bound to an empty string that would look like a guarantee.
    ///
    /// The principal is a parameter rather than always `self.principal` because a gateway makes
    /// this call *for* somebody (item 2 row 11): see [`Self::call_as`].
    fn present(&self, principal: &str, export: &str, body: Option<&[u8]>) -> PresentedCall {
        // **Strictly later than the last one this client minted**, so two calls with the same
        // principal, export and body inside one millisecond are two credentials and not one the
        // partner's edge would refuse the second time as a replay. A step forward of a
        // millisecond is far inside any skew tolerance.
        let wall = now_ms();
        let now = match self.last_issued_ms.fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |last| Some(wall.max(last.saturating_add(1))),
        ) {
            Ok(last) | Err(last) => wall.max(last.saturating_add(1)),
        };
        PresentedCall::sign_with(
            &FederatedCaller {
                origin_domain: self.origin.clone(),
                destination_domain: self.partner.clone(),
                principal: principal.to_string(),
                export: export.to_string(),
                issued_at_ms: now,
                expires_at_ms: now + self.credential_lifetime.as_millis() as u64,
                body_sha256: body.map(FederatedCaller::digest_of),
            },
            &self.signing_key,
        )
    }

    fn endpoint(&self, id: &str) -> Option<&GatewayEndpoint> {
        self.endpoints.iter().find(|e| e.id == id)
    }

    /// Fetch the catalogue from the first gateway that answers, and bring the link to `Ready`.
    /// Returns the exports this domain has been granted. A gateway whose catalogue is refused is counted, and the next is
    /// asked; so it is after an HTTP error, a reply that is no catalogue, or silence. When none is good the answer is the
    /// first of the most telling kind, in that order. A key that is not pinned ends the search. **Every error leaves the
    /// link `Down`.**
    pub async fn connect(&self) -> Result<Vec<String>, ClientError> {
        let answer = self.fetch_catalogue().await;
        if answer.is_err() {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).link.disconnected();
        }
        answer
    }

    /// [`Self::connect`], leaving the link as it was on an error.
    async fn fetch_catalogue(&self) -> Result<Vec<String>, ClientError> {
        if let Some(ep) = self.insecure_endpoint() {
            return Err(ClientError::Tls(TlsRefusal::PlaintextEndpoint {
                gateway: ep.id.clone(),
                base_url: ep.base_url.clone(),
            }));
        }
        // Discovery is this domain's own act — *what may we see?* — not any one caller's, so it
        // carries the configured principal even when a call made through it will not.
        let presented = self.present(&self.principal, CATALOG_EXPORT, None);
        // What to answer when no gateway's catalogue is good, and how telling it is.
        let mut worst: Option<(u8, ClientError)> = None;
        // The gateways a request went out to. A refusal made here counts as one only while there is none: each names the ones before it.
        let mut asked: Vec<String> = Vec::new();
        let mut passed_over = |telling: u8, why: ClientError| {
            if worst.as_ref().is_none_or(|(t, _)| telling > *t) {
                worst = Some((telling, why));
            }
        };
        for gw in &self.endpoints {
            if !self.egress_permits(&gw.base_url) {
                // Refused locally: the policy does not permit the host, so nothing is dialled. Least telling of all: a gateway that
                // was asked and is silent is what the caller has to hear of.
                passed_over(0, ClientError::Egress { gateway: gw.id.clone(), base_url: gw.base_url.clone(), attempted_via: vec![gw.id.clone()] });
                continue;
            }
            let url = format!("{}{}", gw.base_url, CATALOG_PATH);
            asked.push(gw.id.clone());
            let sent = self.http.get(&url).header(HEADER_FEDERATED_CALL, presented.to_header_value()).send().await;
            let resp = match sent {
                Ok(r) => r,
                Err(e) if pin_mismatch(&e).is_some() => {
                    // Not tried elsewhere and not reported as silence: an endpoint presenting a key
                    // this domain does not pin is either the partner having rotated without saying
                    // so, or not the partner. Moving quietly to the next gateway would turn an
                    // authentication failure into a latency blip in a log nobody reads.
                    return Err(ClientError::Tls(TlsRefusal::PinMismatch {
                        gateway: gw.id.clone(),
                        presented: pin_mismatch(&e).map(|m| crate::federation::pinning::hex32(&m.presented)),
                        attempted_via: asked,
                    }));
                }
                Err(e) => {
                    passed_over(1, ClientError::Outcome(CallOutcome::DeliveryUnknown {
                        attempted_via: asked.clone(),
                        reason: e.to_string(),
                    }));
                    continue;
                }
            };
            let status = resp.status().as_u16();
            let body = match resp.text().await {
                Ok(b) => b,
                Err(e) => {
                    passed_over(2, ClientError::Transport { message: e.to_string(), attempted_via: asked.clone() });
                    continue;
                }
            };
            if status != 200 {
                let message = serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
                    .unwrap_or(body);
                passed_over(3, ClientError::Refused { status, code: None, message });
                continue;
            }
            let reply: CatalogReply = match serde_json::from_str(&body) {
                Ok(r) => r,
                Err(e) => {
                    passed_over(2, ClientError::Transport { message: format!("catalogue reply: {e}"), attempted_via: asked.clone() });
                    continue;
                }
            };
            let now = now_ms();
            let good = reply
                .verify(&self.partner, &self.origin, &self.trust, now)
                .and_then(|()| reply.is_answer_to(presented.issued_at_ms, now, self.clock_tolerance));
            if let Err(why) = good {
                passed_over(4, self.refuse_catalogue(&gw.id, why));
                continue;
            }
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());

            // Inside the tolerance, an old signed reply still verifies. The revision is what
            // orders those, and the rule is the consumer's to keep: never accept a lower one than it
            // has already accepted. Checked *after* the signature and the domain, so a replay is
            // reported as a replay rather than as whichever check came first.
            if let Some(seen) = s.highest_revision
                && reply.policy_revision < seen
            {
                drop(s);
                passed_over(4, self.refuse_catalogue(&gw.id, CatalogRefusal::StaleRevision { seen, offered: reply.policy_revision }));
                continue;
            }
            s.highest_revision = Some(reply.policy_revision);

            s.link.connected();
            s.resolver.observe(CatalogObservation {
                partner: self.partner.clone(),
                observed_by: gw.id.clone(),
                // A stored instant, constructed by the seam; its age is only ever read through
                // `mono_elapsed` in the resolver.
                observed_at: mycelium_core::sim_seam::mono_instant(),
                exports: reply.exports.clone(),
            });
            s.link.discovery_refreshed();
            s.last_catalogue = Some(reply.exports.clone());
            return Ok(reply.exports);
        }
        Err(worst.map_or_else(|| ClientError::Transport { message: "no gateway configured".to_string(), attempted_via: Vec::new() }, |(_, why)| why))
    }

    /// Mark the link down: discovery is forgotten, and the next call is refused with no HTTP until
    /// `connect` succeeds again.
    pub fn disconnect(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.link.disconnected();
        s.resolver.forget(&self.partner);
        s.last_catalogue = None;
    }

    /// Retire one of the partner's gateways (it was replaced, or is known dead): it is never
    /// admitted again. Its endpoint stays configured so an in-flight release for it is harmless.
    /// Returns whether it was in the pool.
    pub fn retire_gateway(&self, gateway_id: &str) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).pool.retire(gateway_id)
    }

    /// Revoke the partner on this side: no call is ever admitted again, whatever it answers.
    pub fn revoke(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.link.revoke();
        s.resolver.forget(&self.partner);
    }

    /// Invoke `export` on the partner with `text` as the A2A message, and return the task's first
    /// text artifact. See the module docs for the sequence and where each refusal comes from.
    ///
    /// The credential names this client's configured principal. When the call is made *for*
    /// somebody — a gateway dispatching an SDK client's request — use [`Self::call_as`].
    pub async fn call(&self, export: &str, text: &str, repeatability: Repeatability) -> Result<String, ClientError> {
        self.call_as(&self.principal.clone(), export, text, repeatability).await
    }

    /// [`Self::call`], with the credential naming `principal` instead of this client's configured
    /// one — **item 7's caller identity, one boundary further out** (item 2 row 11).
    ///
    /// A gateway that exposes federation to local SDK clients is a deputy: it holds the domain's
    /// signing key and the partner's trust, and it makes the call for a client who has neither. If
    /// it minted every credential under its own configured principal, the partner's evidence would
    /// record *the gateway's service account* for work it never asked for — the confused deputy
    /// item 7 removed inside a domain, reintroduced across one. So the principal comes from the
    /// **authenticated local caller** and never from the request body; `src/agent/http/federation_routes.rs` is the
    /// one place in this crate that calls this, and that is where the rule is enforced.
    ///
    /// What this does **not** change: the credential still says *this domain vouches for this
    /// caller*, and the partner's grant is still keyed on the domain and the export, never on the
    /// principal. A partner that has granted us `invoice.status` has granted it to us, whoever here
    /// asks. Carrying the principal buys attribution and the partner's own authorisation input, not
    /// a second authorisation layer of ours.
    pub async fn call_as(
        &self,
        principal: &str,
        export: &str,
        text: &str,
        repeatability: Repeatability,
    ) -> Result<String, ClientError> {
        if principal.is_empty() {
            return Err(ClientError::Principal("empty".to_string()));
        }
        if !principal.is_ascii() {
            return Err(ClientError::Principal("not ASCII".to_string()));
        }
        if let Some(ep) = self.insecure_endpoint() {
            return Err(ClientError::Tls(TlsRefusal::PlaintextEndpoint {
                gateway: ep.id.clone(),
                base_url: ep.base_url.clone(),
            }));
        }
        // Critical section 1: admit, resolve, take a slot. No HTTP has happened if this fails.
        let first = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.link.admit().map_err(ClientError::Link)?;
            s.resolver.resolve(&self.partner, export).map_err(ClientError::Resolve)?;
            s.pool.admit(&self.partner, &[]).map_err(ClientError::Outcome)?
        };
        let mut slot = Slot { client: self, gateway: Some(first.clone()) };
        let mut attempted = vec![first.clone()];
        let mut gateway = first;
        loop {
            let Some(ep) = self.endpoint(&gateway) else {
                // A pool id with no endpoint is a configuration fault, treated as a silent gateway.
                match self.silent(repeatability, &mut attempted, &mut slot, "gateway id has no endpoint") {
                    Ok(next) => { gateway = next; continue; }
                    Err(e) => return Err(e),
                }
            };
            let body_bytes = request_body(export, text);
            let presented = self.present(principal, export, Some(&body_bytes));
            if !self.egress_permits(&ep.base_url) {
                // Refused before any byte is sent to this gateway.
                return Err(ClientError::Egress { gateway: ep.id.clone(), base_url: ep.base_url.clone(), attempted_via: attempted });
            }
            let sent = self
                .http
                .post(format!("{}/a2a", ep.base_url))
                .header(HEADER_FEDERATED_CALL, presented.to_header_value())
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body_bytes)
                .send()
                .await;
            let resp = match sent {
                Ok(r) => r,
                Err(e) if pin_mismatch(&e).is_some() => {
                    // The call ends here rather than becoming `DeliveryUnknown`: the handshake failed, so nothing was
                    // sent to this gateway.
                    return Err(ClientError::Tls(TlsRefusal::PinMismatch {
                        gateway: gateway.clone(),
                        presented: pin_mismatch(&e).map(|m| crate::federation::pinning::hex32(&m.presented)),
                        attempted_via: attempted,
                    }));
                }
                Err(e) => match self.silent(repeatability, &mut attempted, &mut slot, &e.to_string()) {
                    Ok(next) => { gateway = next; continue; }
                    Err(err) => return Err(err),
                },
            };
            // Critical section 2: the slot comes back whatever the answer was.
            drop(slot);
            let status = resp.status().as_u16();
            let value: serde_json::Value = match resp.text().await {
                Ok(t) => serde_json::from_str(&t).unwrap_or(serde_json::Value::String(t)),
                Err(e) => return Err(ClientError::Transport { message: e.to_string(), attempted_via: attempted }),
            };
            if status != 200 {
                let message = value.get("error").and_then(|e| e.as_str()).map(str::to_owned).unwrap_or_else(|| value.to_string());
                let reason = value.get("reason").and_then(|r| r.as_str());
                return Err(not_a_result(status, None, reason, message, attempted));
            }
            if let Some(err) = value.get("error") {
                let code = err.get("code").and_then(|c| c.as_i64());
                let reason = err.get("data").and_then(|d| d.get("reason")).and_then(|r| r.as_str());
                let message = err.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string();
                return Err(not_a_result(status, code, reason, message, attempted));
            }
            return value["result"]["artifacts"][0]["parts"][0]["text"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| ClientError::Transport { message: format!("reply is not an A2A task: {value}"), attempted_via: attempted });
        }
    }

    fn silent(&self, repeatability: Repeatability, attempted: &mut Vec<String>, slot: &mut Slot<'_>, reason: &str) -> Result<String, ClientError> {
        slot.gateway = None; // `on_gateway_silent` gives this one back, and takes the next
        let next = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            on_gateway_silent(&mut s.pool, &self.partner, repeatability, attempted, reason).map_err(ClientError::Outcome)?
        };
        slot.gateway = Some(next.clone());
        Ok(next)
    }
}

/// The error for a partner's answer that is no result. A refusal by the second gateway says nothing about the first, which
/// went silent and may have run the call.
fn not_a_result(status: u16, code: Option<i64>, reason: Option<&str>, message: String, attempted_via: Vec<String>) -> ClientError {
    use super::answer::{partner_says, PartnerSays};
    match partner_says(status, code, reason) {
        PartnerSays::Refused if attempted_via.len() <= 1 => ClientError::Refused { status, code, message },
        _ => ClientError::OutcomeUnknown { status, code, message, attempted_via },
    }
}

/// One call's slot at a partner's gateway: given back however the call ends, a caller that stops waiting for it included.
struct Slot<'a> {
    client: &'a FederationClient,
    gateway: Option<String>,
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        if let Some(gateway) = self.gateway.take() {
            self.client.state.lock().unwrap_or_else(|e| e.into_inner()).pool.release(&gateway, &self.client.partner);
        }
    }
}

#[cfg(test)]
mod redirect_tests {
    use super::*;

    /// **Realignment repairs R3 (F03's federation row).** The federation client carries its
    /// credential in `x-mycelium-federation-call`, a header reqwest does not strip on a cross-host
    /// redirect, so following one would hand the credential to whatever host the partner named. The
    /// client follows **no** redirects.
    #[tokio::test]
    async fn the_federation_client_follows_no_redirect() {
        use crate::test_util::{spawn_counting_listener, spawn_redirector};
        use std::sync::atomic::Ordering;
        let (elsewhere, hits) = spawn_counting_listener("{}").await;
        let hop = spawn_redirector(307, format!("http://127.0.0.1:{elsewhere}/")).await;
        let c = http_client(DEFAULT_CONNECT_TIMEOUT, DEFAULT_REQUEST_TIMEOUT, &[]);
        let r = c.post(format!("http://localhost:{hop}/")).header("x-mycelium-federation-call", "credential").send().await;
        assert!(r.map(|r| r.status().is_redirection()).unwrap_or(true), "the redirect is returned, not followed");
        assert_eq!(hits.load(Ordering::SeqCst), 0, "the credential never reaches the redirect target");
    }
}

#[cfg(test)]
mod issue_time_tests {
    use super::*;

    /// **Every credential this client mints is a different credential**, so the partner's replay
    /// guard never refuses an honest second call. A thousand back to back, far faster than one a
    /// millisecond: each `issued_at_ms` strictly later than the last, and each signed form distinct.
    #[test]
    fn every_minted_credential_is_strictly_later_than_the_last() {
        let origin = DomainId::new("beta.example").unwrap();
        let partner = DomainId::new("alpha.example").unwrap();
        let client = FederationClient::new(
            origin,
            "svc/billing",
            ed25519_dalek::SigningKey::from_bytes(&[3; 32]),
            crate::federation::PartnerTrust::new(partner, ed25519_dalek::SigningKey::from_bytes(&[90; 32]).verifying_key().to_bytes()),
            vec![GatewayEndpoint { id: "gw".into(), base_url: "https://127.0.0.1:1".into() }],
            1,
            Duration::from_secs(30),
        ).unwrap();
        let minted: Vec<PresentedCall> = (0..1_000).map(|_| client.present("svc/billing", "demo/whoami", Some(b"{}"))).collect();
        assert!(minted.windows(2).all(|w| w[1].issued_at_ms > w[0].issued_at_ms), "issue times strictly increase");
        let signed: std::collections::HashSet<String> = minted.iter().map(PresentedCall::to_header_value).collect();
        assert_eq!(signed.len(), 1_000, "no two credentials are the same signed bytes");
    }

    /// **A client can meet a partner that honours only short credentials**: what it mints claims the lifetime it was set,
    /// 60 s unless set. Without the setter, a partner whose `CallPolicy::max_lifetime` is under 60 s refuses every call
    /// (`LifetimeTooLong`).
    #[test]
    fn a_minted_credential_claims_the_lifetime_the_client_was_given() {
        let client = || FederationClient::new(
            DomainId::new("beta.example").unwrap(),
            "svc/billing",
            ed25519_dalek::SigningKey::from_bytes(&[3; 32]),
            crate::federation::PartnerTrust::new(DomainId::new("alpha.example").unwrap(), ed25519_dalek::SigningKey::from_bytes(&[90; 32]).verifying_key().to_bytes()),
            vec![GatewayEndpoint { id: "gw".into(), base_url: "https://127.0.0.1:1".into() }],
            1,
            Duration::from_secs(30),
        ).unwrap();
        let claims = |c: FederationClient| { let p = c.present("svc/billing", "demo/whoami", None); p.expires_at_ms - p.issued_at_ms };
        assert_eq!(claims(client()), 60_000, "the default");
        assert_eq!(claims(client().with_credential_lifetime(Duration::from_secs(20))), 20_000, "the lifetime set");
    }

    /// **Two clients of one domain never mint one credential** (#696's review). Same origin, same
    /// principal, same export and text: what makes their credentials differ when both mint in one
    /// millisecond is the body each binds, so every body this client builds is a different body.
    #[test]
    fn every_request_body_is_a_different_body() {
        let bodies: std::collections::HashSet<Vec<u8>> = (0..1_000).map(|_| request_body("demo/whoami", "?")).collect();
        assert_eq!(bodies.len(), 1_000, "a body built twice for the same call is two bodies");
        let v: serde_json::Value = serde_json::from_slice(&request_body("demo/whoami", "?")).unwrap();
        assert_eq!((v["method"].as_str(), v["params"]["skillId"].as_str()), (Some("tasks/send"), Some("demo/whoami")));
        assert!(v["id"].as_u64().is_some_and(|id| id >= 1), "{v}");
    }
}
