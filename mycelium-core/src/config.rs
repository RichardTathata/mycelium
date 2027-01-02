//! Configuration for all gossip protocol components.
//!
//! The primary type is [`GossipConfig`], which is passed to `GossipAgent::new`.
//! All fields have documented defaults. Use [`GossipConfig::default()`] as a starting point and
//! override only the fields that matter for your deployment.
//!
//! Config can also be loaded from a TOML file via [`GossipConfig::load_from_file`] and overridden
//! at runtime via `GOSSIP_*` environment variables.

use serde::{Deserialize, Serialize};
use std::{collections::HashMap, env, fs, path::{Path, PathBuf}};
use crate::error::GossipError;
use crate::NodeId;

/// OIDC SSO configuration (WS4). Plain configuration data — it lives here in core
/// `config` (not the upper `oidc` verifier module) so `GossipConfig` never names an
/// upper-layer type. The verifier logic (`agent::oidc::OidcVerifier`, JWKS fetch,
/// `validate_token`) stays in the upper crate and imports this struct. The IdP's
/// signing keys are not configured here — they are fetched from the JWKS at runtime,
/// so vendor differences stay configuration.
///
/// # Construction
///
/// `#[non_exhaustive]` (critique plan CR12): outside this crate, start from `OidcConfig::default()` and assign the
/// fields you set, so a field added in a MINOR breaks no caller. A struct literal is refused, with
/// `..Default::default()` or without (`docs/guide/deprecations.md` §109).
/// (Under the `compliance` feature.)
///
/// ```
/// let mut c = mycelium_core::config::OidcConfig::default();
/// c.issuer = "https://idp.example".into();
/// c.audience = "mycelium".into();
/// # let _ = c;
/// ```
///
/// The same fields as a literal do not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let c = mycelium_core::config::OidcConfig { issuer: "https://idp.example".into(), audience: "mycelium".into(), ..Default::default() };
/// # let _ = c;
/// ```
/// ```compile_fail
/// let c = mycelium_core::config::OidcConfig { issuer: "https://idp.example".into(), audience: "mycelium".into(), group_claim: "groups".into(), group_scopes: Default::default(), jwks_uri: None, exchange_audience: None, exchange_client_id: None, exchange_max_lifetime_secs: None, exchange_token_endpoint: None, exchange_client_secret_env: None };
/// # let _ = c;
/// ```
#[cfg(feature = "compliance")]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OidcConfig {
    /// Expected `iss` claim — the IdP issuer URL. Also the discovery base
    /// (`{issuer}/.well-known/openid-configuration`) when `jwks_uri` is absent.
    pub issuer: String,
    /// Expected `aud` claim — this deployment's client/application id.
    pub audience: String,
    /// JWT claim holding the user's groups/roles (default `"groups"`; Entra often
    /// uses `"roles"`, Keycloak a nested path — config, not code).
    #[serde(default = "default_group_claim")]
    pub group_claim: String,
    /// Maps an IdP group name to the gateway scopes it grants. A principal's
    /// scopes are the union over its groups.
    #[serde(default)]
    pub group_scopes: HashMap<String, Vec<String>>,
    /// Explicit JWKS URI. If `None`, derive from `issuer` via discovery.
    #[serde(default)]
    pub jwks_uri: Option<String>,
    /// Identity-and-lifecycle I5 (D6): the audience of a token the gateway exchanges for (RFC 8693) and a provider
    /// checks an exchanged token (`ot`) against. **The verify trigger**: set, this node verifies every `ot` it receives
    /// and refuses an `oidc:` principal's action without one; unset, it verifies nothing. (Exchanging is
    /// [`exchange_token_endpoint`](Self::exchange_token_endpoint)'s trigger, which requires this, so an exchanging node
    /// always verifies too.)
    #[serde(default)]
    pub exchange_audience: Option<String>,
    /// I5: the IdP client the gateway exchanges as, and the `azp` a provider accepts on an exchanged token. Required when
    /// `exchange_audience` is set (`oidc_exchange_client_unset`).
    #[serde(default)]
    pub exchange_client_id: Option<String>,
    /// I5: the longest lifetime, `exp − iat` in seconds, a provider accepts on an exchanged token. Default
    /// [`DEFAULT_EXCHANGE_MAX_LIFETIME_SECS`] (300), at most [`EXCHANGE_MAX_LIFETIME_CEILING_SECS`] (3 600).
    #[serde(default)]
    pub exchange_max_lifetime_secs: Option<u64>,
    /// I5: the IdP's token endpoint a gateway exchanges at (RFC 8693). **The exchange trigger** (the maintainer's
    /// decision of 2026-11-11): set, this node exchanges an OIDC user's token for every action its gateway dispatches,
    /// whatever its HTTP port; unset, it exchanges nothing. Set, it requires `exchange_audience`
    /// (`oidc_exchange_audience_unset`) — so an exchanging node always verifies too — and `exchange_client_id`
    /// (`oidc_exchange_client_unset`), and must be `https` unless its host is loopback (`oidc_exchange_endpoint_insecure`).
    #[serde(default)]
    pub exchange_token_endpoint: Option<String>,
    /// I5: the **name** of the environment variable holding the gateway's client secret at the IdP — read once, at
    /// `start()`, never written into configuration. Default [`DEFAULT_EXCHANGE_SECRET_ENV`]. With
    /// `exchange_token_endpoint` set, a variable that is unset or empty refuses the start (`oidc_exchange_secret_unset`);
    /// without it, the variable is not read.
    #[serde(default)]
    pub exchange_client_secret_env: Option<String>,
}

/// I5: the environment variable a gateway reads its exchange client secret from when `exchange_client_secret_env`
/// names none.
#[cfg(feature = "compliance")]
pub const DEFAULT_EXCHANGE_SECRET_ENV: &str = "MYCELIUM_OIDC_EXCHANGE_SECRET";

/// I5: the default longest lifetime of an exchanged token a provider accepts, in seconds.
#[cfg(feature = "compliance")]
pub const DEFAULT_EXCHANGE_MAX_LIFETIME_SECS: u64 = 300;
/// I5: the most `exchange_max_lifetime_secs` may be set to.
#[cfg(feature = "compliance")]
pub const EXCHANGE_MAX_LIFETIME_CEILING_SECS: u64 = 3_600;

/// What an `[oidc]` table becomes in a build without `compliance`: a value that **parses** — so the
/// table is seen rather than dropped by `GossipConfig`'s unknown-key tolerance — and that
/// `GossipAgent::start()` refuses by name, since nothing in this build can enforce it (I1 audit of
/// `docs/plans/guarantees-and-rule-catalogue.md`, finding `gw.oidc`, 2026-10-02: the dropped table left
/// the gateway open).
#[cfg(not(feature = "compliance"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OidcNotInBuild;

#[cfg(not(feature = "compliance"))]
impl<'de> Deserialize<'de> for OidcNotInBuild {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        serde::de::IgnoredAny::deserialize(d).map(|_| OidcNotInBuild)
    }
}

#[cfg(not(feature = "compliance"))]
impl Serialize for OidcNotInBuild {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        s.serialize_map(Some(0))?.end()
    }
}

#[cfg(feature = "compliance")]
fn default_group_claim() -> String { "groups".to_string() }

/// I5 (#760's review, L2): a token endpoint the exchange may use — `https`, or `http` to a loopback host (a test's IdP,
/// or one on the same machine). Parsed as the client parses it.
#[cfg(feature = "compliance")]
pub fn exchange_endpoint_is_secure(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else { return false };
    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// The values a TOML `[oidc]` table naming only `issuer` and `audience` gets (#759's review, M3): the claim `groups`,
/// no group scopes, discovery for the JWKS, and no exchanged-token verification. `issuer` and `audience` are empty and
/// must be set — `let mut c = OidcConfig::default(); c.issuer = …; c.audience = …;`, the construction path outside this
/// crate (`#[non_exhaustive]`, critique plan CR12), so a field added later does not break it.
#[cfg(feature = "compliance")]
impl Default for OidcConfig {
    fn default() -> Self {
        Self {
            issuer: String::new(),
            audience: String::new(),
            group_claim: default_group_claim(),
            group_scopes: HashMap::new(),
            jwks_uri: None,
            exchange_audience: None,
            exchange_client_id: None,
            exchange_max_lifetime_secs: None,
            exchange_token_endpoint: None,
            exchange_client_secret_env: None,
        }
    }
}

#[cfg(feature = "compliance")]
impl OidcConfig {
    /// I5: the environment variable this gateway reads its exchange client secret from.
    pub fn exchange_secret_env(&self) -> &str {
        self.exchange_client_secret_env.as_deref().unwrap_or(DEFAULT_EXCHANGE_SECRET_ENV)
    }

    /// I5: the longest lifetime of an exchanged token this node accepts, in seconds.
    pub fn exchange_max_lifetime(&self) -> u64 {
        self.exchange_max_lifetime_secs.unwrap_or(DEFAULT_EXCHANGE_MAX_LIFETIME_SECS)
    }

    /// Gateway scopes granted to a principal in `groups` (union, deduplicated).
    pub fn scopes_for_groups(&self, groups: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for g in groups {
            if let Some(scopes) = self.group_scopes.get(g) {
                for s in scopes {
                    if !out.contains(s) {
                        out.push(s.clone());
                    }
                }
            }
        }
        out
    }
}

/// TLS configuration for mTLS peer connections and node identity signing.
///
/// All fields are optional. With `auto_cert_dir` alone a node makes its own CA there, which founds a fleet, and its own key
/// and certificate; nodes meant to be one fleet share the directory. **Every CA certificate and key file must be one made for
/// 3.0** (`mycelium tls ca`, `mycelium tls issue`, or a node here): any other is refused at start by name
/// (`docs/guide/deprecations.md` §268).
///
/// Only meaningful when the `tls` crate feature is enabled. Has no effect when
/// the feature is disabled.
///
/// # Construction
///
/// `#[non_exhaustive]` (critique plan CR12): outside this crate, start from `TlsConfig::default()` and assign the
/// fields you set, so a field added in a MINOR breaks no caller. A struct literal is refused, with
/// `..Default::default()` or without (`docs/guide/deprecations.md` §109).
///
/// ```
/// let mut c = mycelium_core::config::TlsConfig::default();
/// c.auto_cert_dir = "/var/lib/mycelium/tls".into();
/// # let _ = c;
/// ```
///
/// The same fields as a literal do not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let c = mycelium_core::config::TlsConfig { auto_cert_dir: "/var/lib/mycelium/tls".into(), ..Default::default() };
/// # let _ = c;
/// ```
/// ```compile_fail
/// let c = mycelium_core::config::TlsConfig { cert_pem: None, key_pem: None, ca_cert_pem: None, auto_cert_dir: "/var/lib/mycelium/tls".into() };
/// # let _ = c;
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct TlsConfig {
    /// Path to a PEM-encoded node certificate, **pre-issued off-node** (`mycelium tls issue`). With
    /// it the node starts from the CA certificate alone and never needs or mints the CA key
    /// (`id.ca_key_off_node`); `key_pem` must name its key. `None` = re-sign a node cert at every
    /// start with the CA key, which must then be on this node (minted here when absent).
    pub cert_pem: Option<PathBuf>,
    /// Path to the node's private key file, as `mycelium tls issue --node` writes it: an Ed25519 PKCS#8 block and an
    /// ML-DSA-65 seed block. `None` = `{auto_cert_dir}/{node}.key`, made when absent.
    pub key_pem: Option<PathBuf>,
    /// Path to the PEM-encoded cluster CA certificate used to verify peers.
    /// `None` = look for `{auto_cert_dir}/ca-cert.pem`; generate if absent. When set, no CA is ever generated: without
    /// `cert_pem`, its key must be `{auto_cert_dir}/ca-key.pem`, or the start is refused.
    pub ca_cert_pem: Option<PathBuf>,
    /// Directory where auto-generated cert/key/CA files are stored.
    /// Defaults to `"./mycelium-tls/"` relative to the working directory.
    pub auto_cert_dir: PathBuf,
}

impl Default for TlsConfig {
    fn default() -> Self {
        Self {
            cert_pem:     None,
            key_pem:      None,
            ca_cert_pem:  None,
            auto_cert_dir: PathBuf::from("./mycelium-tls/"),
        }
    }
}

/// `GossipConfig::max_bulk_payload_bytes`' default: 64 MiB.
pub const DEFAULT_MAX_BULK_PAYLOAD_BYTES: u64 = 64 * 1024 * 1024;
/// The largest `GossipConfig::max_bulk_payload_bytes` `validate()` accepts: 16 GiB.
pub const MAX_BULK_PAYLOAD_BYTES_CEILING: u64 = 16 * 1024 * 1024 * 1024;

/// Native TLS for the embedded HTTP **gateway** (SOC 2 audit-gap WS-A, 2026-07-22).
///
/// Distinct from [`TlsConfig`], which is the mutually-authenticated **gossip** transport.
/// The gateway serves ordinary HTTP clients (SDKs, curl, browsers) that do not present a
/// client cert, so this is **server-side TLS only** (no client-cert demand). Set it so bearer
/// tokens / JWTs are never sent in cleartext; leave `GossipConfig::gateway_tls` `None`
/// (default) to keep today's plaintext behaviour and front the gateway with a TLS-terminating
/// proxy instead. See `docs/operations/gateway-tls.md`.
///
/// `cert_pem_path` and `key_pem_path` both `None` = **reuse the node identity cert** from
/// [`TlsConfig`] (requires the `tls` feature and `GossipConfig::tls`); the gateway then presents the
/// current identity at every handshake, a rotation included. That cert carries an IP SAN, so it fits
/// CA-pinning SDK clients and proxied setups but not hostname/browser trust; supply `cert_pem_path` +
/// `key_pem_path` with a real hostname SAN for that — read once at `start()`, not re-read (replace
/// the files and restart to rotate an operator certificate). Three fields in all: the third,
/// `bulk_ca_pem_path`, is the roots a bulk fetch verifies a peer's gateway with, required beside an
/// operator certificate.
///
/// # Construction
///
/// `#[non_exhaustive]` (critique plan CR12): outside this crate, start from `GatewayTlsConfig::default()` and assign the
/// fields you set, so a field added in a MINOR breaks no caller. A struct literal is refused, with
/// `..Default::default()` or without (`docs/guide/deprecations.md` §109).
///
/// ```
/// let mut c = mycelium_core::config::GatewayTlsConfig::default();
/// c.cert_pem_path = Some("gw.pem".into());
/// c.key_pem_path = Some("gw.key".into());
/// # let _ = c;
/// ```
///
/// The same fields as a literal do not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let c = mycelium_core::config::GatewayTlsConfig { cert_pem_path: Some("gw.pem".into()), key_pem_path: Some("gw.key".into()), ..Default::default() };
/// # let _ = c;
/// ```
/// ```compile_fail
/// let c = mycelium_core::config::GatewayTlsConfig { cert_pem_path: Some("gw.pem".into()), key_pem_path: Some("gw.key".into()), bulk_ca_pem_path: None };
/// # let _ = c;
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct GatewayTlsConfig {
    /// Server cert chain (PEM). `None` = reuse the node identity cert.
    pub cert_pem_path: Option<PathBuf>,
    /// Private key (PEM, PKCS8). Required iff `cert_pem_path` is `Some`.
    pub key_pem_path: Option<PathBuf>,
    /// The CA certificate(s) (PEM) a **bulk fetch** trusts for a peer's gateway certificate
    /// (external review 2026-10-31, R7). A caller whose gateway serves TLS sends an `https` ticket,
    /// and the node that fetches the staged payload verifies the caller's gateway certificate
    /// against these roots — by the caller's IP address, which the certificate must name. `None`
    /// or not, the fleet CA from `[tls]` is trusted too, with the mesh's removal and revocation
    /// checks: a fetch's roots are the union, so a fleet mixing node-cert and operator-cert gateways
    /// verifies both (a fleet certificate the fleet check refuses is never re-tried against these).
    /// On a node serving a gateway (`http_port` set) on an operator certificate (`cert_pem_path`),
    /// `start()` refuses by name without it, and refuses unless the node's own certificate verifies
    /// against it for the node's own IP address — the address peers fetch from.
    pub bulk_ca_pem_path: Option<PathBuf>,
}

/// A key of a configuration file that the configuration does not read, with where it stands and what it was set to.
struct UnknownEntry {
    path:  String,
    key:   String,
    value: toml::Value,
}

/// Whether this node runs under the **enforced domain profile** (v3 contracts axis, item 2 PR 1 —
/// `docs/design/federated-domains.md` §9).
///
/// A domain is one independently admitted gossip mesh (§1 of that record). The enforced profile is
/// the configuration in which that sentence is true rather than aspirational, and it is a
/// *refusal*, not advice: `validate()` rejects a configuration that claims the profile and does not
/// meet it, at construction, before a socket is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DomainProfile {
    /// **Default.** Today's behaviour, unchanged — every existing configuration keeps working and
    /// nothing new is required of it.
    #[default]
    Open,
    /// The profile a federated deployment runs: **TLS required, SWIM off**.
    ///
    /// The SWIM requirement is specific rather than precautionary. SWIM's control datagrams are
    /// **unauthenticated UDP** — `mycelium-core/src/swim.rs` signs nothing — so a membership
    /// protocol any host on the path can forge is not one to run at a federation boundary. TLS is
    /// required because admission *is* the domain: without it there is no per-node CA root, and
    /// "independently admitted" has no mechanism behind it.
    ///
    /// **Note for operators:** `swim_failure_detector` defaults to **on**, so turning this profile
    /// on without also turning SWIM off is refused at `validate()` — deliberately loudly, rather
    /// than by quietly disabling SWIM underneath you. Changing a liveness mechanism is not
    /// something a profile flag should do behind your back.
    ///
    /// What this profile does **not** claim: process isolation between domains (the deployment's
    /// claim, not the library's), or that federation is implemented — PRs 2–7 build that. It claims
    /// exactly that this node is configured the way a domain member must be.
    Enforced,
}

/// The guarantee profiles a node can start under (`GossipConfig::profile`); the sets they require are
/// defined beside the registry, `mycelium::guarantee`.
pub const PROFILE_NAMES: &[&str] = &["dev", "secure-single-domain", "secure-multi-domain"];

impl std::str::FromStr for DomainProfile {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "open" => Ok(Self::Open),
            "enforced" => Ok(Self::Enforced),
            other => Err(format!("unknown domain profile '{other}' (expected 'open' or 'enforced')")),
        }
    }
}

/// A gateway bearer token paired with its OAuth2-style scope grants.
///
/// Scopes follow the `resource:verb` convention (`kv:read`, `kv:write`,
/// `mesh:write`, `consensus:read`, …). A route admits a token when the token
/// holds the route's required scope, or the superuser wildcard `"*"`.
///
/// Only enforced under the `compliance` crate feature; without it the field is
/// inert and the legacy single-token model (`gateway_auth_token`) applies. The
/// legacy token is equivalent to a scoped token holding `"*"`, so existing
/// deployments upgrade with no behaviour change.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `GatewayToken::new(token, scopes)` (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GatewayToken {
    /// The bearer token presented as `Authorization: Bearer <token>`.
    pub token: String,
    /// Scopes granted to this token. `["*"]` is full access.
    #[serde(default)]
    pub scopes: Vec<String>,
}

impl GatewayToken {
    /// The bearer `token`, holding `scopes`.
    /// `scopes` is taken here though a file may leave it out: a token without one is admitted at no scoped route.
    pub fn new(token: impl Into<String>, scopes: Vec<String>) -> Self {
        Self { token: token.into(), scopes }
    }
}

/// A **named** gateway bearer token (v3 item 7, review finding 2): its principal is
/// `token:{issuer}/{name}` — stable across list reordering and qualified by the issuing gateway
/// (`GossipConfig::gateway_identity_issuer`, default this node's id), so two gateways' first tokens
/// are never the same identity unless the operator gives them the same issuer on purpose.
/// Resolved before [`GatewayToken`] entries, whose principal stays positional (`token:{issuer}/#{i}`).
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `GatewayNamedToken::new(name, token, scopes)` (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct GatewayNamedToken {
    /// Stable identity of this credential within the issuer's namespace (never the secret).
    pub name: String,
    /// The bearer token presented as `Authorization: Bearer <token>`.
    pub token: String,
    /// Scopes granted to this token. `["*"]` is full access.
    #[serde(default)]
    pub scopes: Vec<String>,
}

impl GatewayNamedToken {
    /// The bearer `token` of the credential `name`, holding `scopes`.
    /// `scopes` is taken here though a file may leave it out: a token without one is admitted at no scoped route.
    pub fn new(name: impl Into<String>, token: impl Into<String>, scopes: Vec<String>) -> Self {
        Self { name: name.into(), token: token.into(), scopes }
    }
}

/// A **consent principal's authority at this gateway** (identity-and-lifecycle I7, the maintainer's decision A):
/// `consent:{issuer}/{name}` — the principal a developer's consent certificate (`mycelium-consent://{issuer}/{name}`)
/// names — the scopes its signed decisions hold here, and **the grade this gateway's operator accepts for it**.
///
/// A consent principal presents no bearer: it only signs grant decisions, which any bearer holding `grant:relay`
/// carries. So it has its own table rather than a field on [`GatewayNamedToken`], whose entry would mint a bearer
/// secret for a person who only decides. The one scope it can hold is `grant:issue`
/// ([`GossipConfig::validate`] refuses any other by name, `*` included): a consent key decides grants and does nothing
/// else. Granting it here gives nothing to the same person's `token:{issuer}/{name}` service principal, and the
/// reverse; removing the entry revokes the consent principal alone.
///
/// **`signed_with` binds the grade outside the gossip KV** (the maintainer's decision of 2026-11-17, #810's review,
/// finding 1). A decision is admitted only when three statements agree: the grade the signed body names, the grade
/// of the consent certificate this node read, and the grade written here. The certificate travels in the KV, where
/// any member can write an older, genuine one back and a node that never read the newer one would take its grade;
/// this field is the gateway operator's own configuration, which no member can write. So a node never relies on
/// which certificate reached it first. Re-certifying a key at another grade is therefore two deliberate acts by
/// operators: `tls issue --grade` at the CA, and this field at each gateway.
///
/// `#[non_exhaustive]`: outside this crate, build one with [`GatewayConsentPrincipal::new`] and assign what differs,
/// so a field added later breaks no caller. A struct literal is refused (`docs/guide/deprecations.md` §118).
///
/// ```
/// let mut p = mycelium_core::config::GatewayConsentPrincipal::new("richard", "tty");
/// p.scopes = vec![];
/// # let _ = p;
/// ```
///
/// The same entry as a literal does not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let p = mycelium_core::config::GatewayConsentPrincipal { scopes: vec![], ..mycelium_core::config::GatewayConsentPrincipal::new("richard", "tty") };
/// # let _ = p;
/// ```
/// ```compile_fail
/// let p = mycelium_core::config::GatewayConsentPrincipal { name: "richard".into(), scopes: vec![], signed_with: "tty".into() };
/// # let _ = p;
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct GatewayConsentPrincipal {
    /// The name the consent certificate carries, within this gateway's issuer (`gateway_identity_issuer`).
    pub name: String,
    /// `["grant:issue"]`, or empty (the entry then grants nothing).
    #[serde(default)]
    pub scopes: Vec<String>,
    /// **The one consent grade accepted for this principal's decisions** — `os_presence(macos, unbound)`, `tty` or
    /// `recording`; named as a unit file's rule names grades (`signed_with`), and here exactly one, since a consent
    /// certificate carries one. Required: `validate()` refuses an entry without it, or naming a grade that is not a
    /// consent grade (`service` included). As everywhere, a grade is what the certificate's issuer was told about
    /// the key; this field says which such statement this gateway's operator accepts.
    #[serde(default)]
    pub signed_with: String,
}

impl GatewayConsentPrincipal {
    /// `name` holding `grant:issue`, its decisions accepted at the consent grade `signed_with`.
    pub fn new(name: impl Into<String>, signed_with: impl Into<String>) -> Self {
        Self { name: name.into(), scopes: vec![CONSENT_PRINCIPAL_SCOPE.to_string()], signed_with: signed_with.into() }
    }
}

/// The one scope a [`GatewayConsentPrincipal`] may hold.
pub const CONSENT_PRINCIPAL_SCOPE: &str = "grant:issue";

/// Outbound egress allow-policy (WS3 crown-jewel — blast-radius containment).
///
/// A node-local allowlist of hosts the substrate may reach *outbound*. It is a
/// **documented posture, not a coordinator**: each node enforces its own policy;
/// nothing is centrally assigned. An empty `allow_hosts` (the default) permits
/// all egress — behaviour is unchanged until an operator opts in.
///
/// Enforced at every outbound path the substrate opens: the MCP client bridge
/// (`connect_mcp_server`), LLM backends, capability probes, and — since 2.20.0 —
/// the federation client and the gateway's OIDC discovery/JWKS fetch (a denied
/// issuer refuses `start()`); an object store on the endpoint it dials and the wiki's
/// git mirror. Since 2.23.0 every redirect hop is checked too ([`Self::redirect_verdict`]:
/// at most five, never https → http). A path your own code opens is yours; see the egress
/// runbook (`docs/operations/crown-jewel.md` § 2) and threat model for the full posture.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `EgressPolicy::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EgressPolicy {
    /// Permitted outbound hosts. Empty = allow all. An entry matches a host if it
    /// is equal, or — when the entry starts with `.` — if the host equals or is a
    /// subdomain of it (`.internal` matches `internal` and `api.internal`).
    #[serde(default)]
    pub allow_hosts: Vec<String>,
}

/// A borrowed policy converts by cloning, so every client's `with_egress` takes the node's policy as
/// `agent.egress_policy()` hands it — a reference — or by value (doc-coverage run 20, code gap 5: one
/// client took only a reference, three only a value, and the docs wrote one form for all four).
impl From<&EgressPolicy> for EgressPolicy {
    fn from(p: &EgressPolicy) -> Self {
        p.clone()
    }
}

impl EgressPolicy {
    /// True if outbound to `host` is permitted. Empty allowlist ⇒ permit all.
    pub fn permits_host(&self, host: &str) -> bool {
        if self.allow_hosts.is_empty() {
            return true;
        }
        let host = host.to_ascii_lowercase();
        self.allow_hosts.iter().any(|p| {
            let p = p.to_ascii_lowercase();
            match p.strip_prefix('.') {
                Some(suffix) => host == suffix || host.ends_with(&format!(".{suffix}")),
                None => host == p,
            }
        })
    }

    /// May a client following a redirect take hop number `hop` (1 for the first redirect) from a
    /// URL with scheme `from_scheme` to one with scheme `to_scheme` and host `to_host`?
    ///
    /// **A redirect is a destination** (realignment repairs R3; the review's F03). The allow-list
    /// gated the first URL and every outbound client then followed reqwest's default ten redirects
    /// wherever they led, so an allowed endpoint could send the node's request — an MCP handshake,
    /// a prompt, a JWKS fetch — to a host the list denies. Each crate's HTTP client asks this on
    /// every hop and refuses with the returned reason:
    ///
    /// - the target host must be permitted, exactly as a first URL is (an empty list permits it);
    /// - at most [`MAX_REDIRECT_HOPS`](Self::MAX_REDIRECT_HOPS) hops;
    /// - never from `https` down to `http` — a downgrade drops the transport's confidentiality
    ///   mid-request, which no allow-list entry says was intended.
    ///
    /// A URL with no host is refused. Pure; no I/O.
    pub fn redirect_verdict(&self, hop: usize, from_scheme: &str, to_scheme: &str, to_host: Option<&str>) -> Result<(), String> {
        if hop > Self::MAX_REDIRECT_HOPS {
            return Err(format!("egress: more than {} redirects", Self::MAX_REDIRECT_HOPS));
        }
        if from_scheme.eq_ignore_ascii_case("https") && to_scheme.eq_ignore_ascii_case("http") {
            return Err("egress: a redirect from https to http is refused".into());
        }
        match to_host {
            None => Err("egress: a redirect to a URL with no host is refused".into()),
            Some(h) if !self.permits_host(h) => Err(format!("egress: the redirect target {h} is not on the allow-list")),
            Some(_) => Ok(()),
        }
    }

    /// The most redirects a policy-aware client follows ([`redirect_verdict`](Self::redirect_verdict)).
    pub const MAX_REDIRECT_HOPS: usize = 5;

    /// True if outbound to `url`'s host is permitted. A URL whose host cannot be
    /// parsed is **denied** when a non-empty allowlist is in force (fail closed).
    pub fn permits_url(&self, url: &str) -> bool {
        if self.allow_hosts.is_empty() {
            return true;
        }
        match host_of_url(url) {
            Some(h) => self.permits_host(&h),
            None => false,
        }
    }
}

/// The marker every credential placeholder starts with ([`credential_placeholder`]).
pub const CREDENTIAL_PLACEHOLDER_MARKER: &str = "mycelium-credential:";

/// The **opaque placeholder** a caller holds in place of a secret (post-360 plan row L): put it where
/// the secret would go — an `Authorization: Bearer …` value, an `x-api-key` header, an
/// `OpenAiBackend`'s `api_key`, a `[[serve]]`'s `credential` — and the egress gate
/// (`mycelium::EgressCredentials`) replaces the header that carries it with the binding's value, on a
/// request to the host the binding names and nowhere else. The placeholder itself carries nothing: a
/// leaked environment, log or unit file holding it holds the binding's *name*.
pub fn credential_placeholder(binding: &str) -> String {
    format!("{CREDENTIAL_PLACEHOLDER_MARKER}{binding}")
}

/// The binding names a header value's placeholders name, in order — every `mycelium-credential:NAME`
/// it holds, `NAME` running to the first character outside `[A-Za-z0-9._-]`. Empty when it holds
/// none. A marker with no name after it yields `""`, which no binding is called (so it is refused).
pub fn credential_placeholders_in(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = value;
    while let Some(i) = rest.find(CREDENTIAL_PLACEHOLDER_MARKER) {
        let after = &rest[i + CREDENTIAL_PLACEHOLDER_MARKER.len()..];
        let end = after.find(|c: char| !is_binding_name_char(c)).unwrap_or(after.len());
        out.push(&after[..end]);
        rest = &after[end..];
    }
    out
}

fn is_binding_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// How a credential binding's value is attached to a request ([`CredentialBinding::form`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialForm {
    /// `Authorization: Bearer <value>`.
    Bearer,
    /// `<header>: <value>` — the header named by [`CredentialBinding::header`] (`x-api-key`, …).
    Header,
    /// `Authorization: Basic base64(<username>:<value>)` — the username is
    /// [`CredentialBinding::username`] (not a secret); the value is the password.
    Basic,
}

/// A **credential binding** (post-360 plan row L): a secret the node attaches to an outbound
/// request **at the egress gate**, so the secret need not enter a component's or an activation
/// command's environment. A caller names the binding with its opaque placeholder
/// ([`credential_placeholder`]); the gate resolves it only on a request to [`host`](Self::host)
/// (under [`path_prefix`](Self::path_prefix), over https unless [`allow_plaintext`](Self::allow_plaintext)),
/// refuses the request anywhere else, and drops it on a redirect that leaves the binding.
///
/// This struct holds **where the value comes from, never the value**: it is read once, at
/// `GossipAgent::start()`, into the gate, and nothing here prints it. In TOML:
///
/// ```toml
/// [[egress_credentials]]
/// name      = "openai"
/// host      = "api.openai.com"
/// form      = "bearer"            # or "header" (with header = "x-api-key") or "basic" (with username)
/// value_file = "/run/secrets/openai"   # or value_env = "OPENAI_API_KEY"
/// ```
///
/// Env `GOSSIP_EGRESS_CREDENTIALS` ([`parse_egress_credentials_env`]).
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `CredentialBinding::new(name, host, form)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CredentialBinding {
    /// The binding's name — what a placeholder names. `[A-Za-z0-9._-]+`, unique on the node. Not a secret.
    pub name: String,
    /// The one host the value is attached to — compared exactly (case-insensitive), never as a
    /// suffix: a binding names an endpoint, not a domain.
    pub host: String,
    /// Optionally, a path prefix the request's (normalised) path must be under — `/v1` admits `/v1`
    /// and `/v1/chat/completions`, not `/v10` or `/admin`.
    #[serde(default)]
    pub path_prefix: Option<String>,
    /// How the value is attached.
    pub form: CredentialForm,
    /// The header name, for `form = "header"` (required there, refused elsewhere).
    #[serde(default)]
    pub header: Option<String>,
    /// The username, for `form = "basic"` (required there, refused elsewhere).
    #[serde(default)]
    pub username: Option<String>,
    /// The **name** of an environment variable holding the value, read once at start. One of
    /// `value_env` / `value_file`. The variable stays in the process environment, so a child the
    /// node starts inherits it — `value_file` is the form that keeps the value out of every environment.
    #[serde(default)]
    pub value_env: Option<String>,
    /// A file holding the value (trailing newline trimmed), read once at start. One of `value_env` /
    /// `value_file`.
    #[serde(default)]
    pub value_file: Option<PathBuf>,
    /// Attach over plain `http` to a host that is not loopback. Default `false`: a credential goes
    /// out over `https`, or over `http` only to `localhost` / a loopback address.
    #[serde(default)]
    pub allow_plaintext: bool,
    /// The one port the value is attached on (the URL's port, or its scheme's default). Absent: any
    /// port on the host — **refused for `localhost` in any spelling and for any IP literal** (loopback,
    /// IPv4-mapped, unspecified or not), where every port is a different process and the host alone says
    /// nothing about the recipient.
    #[serde(default)]
    pub port: Option<u16>,
}

/// `Debug` says whether a source is set, never which variable or file — a value pasted into
/// `value_env` or `value_file` would otherwise be printed wherever a config is (row L's re-review).
impl std::fmt::Debug for CredentialBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialBinding")
            .field("name", &self.name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("path_prefix", &self.path_prefix)
            .field("form", &self.form)
            .field("header", &self.header)
            .field("username", &self.username)
            .field("value_env", &self.value_env.as_ref().map(|_| "<redacted>"))
            .field("value_file", &self.value_file.as_ref().map(|_| "<redacted>"))
            .field("allow_plaintext", &self.allow_plaintext)
            .finish()
    }
}

impl CredentialBinding {
    /// A binding with **no value source yet**: assign one of [`value_env`](Self::value_env) or
    /// [`value_file`](Self::value_file), and `header` or `username` where `form` needs it. [`validate`](Self::validate)
    /// refuses a binding without them, as it refuses such an `[[egress_credentials]]` entry.
    pub fn new(name: impl Into<String>, host: impl Into<String>, form: CredentialForm) -> Self {
        Self {
            name: name.into(),
            host: host.into(),
            path_prefix: None,
            form,
            header: None,
            username: None,
            value_env: None,
            value_file: None,
            allow_plaintext: false,
            port: None,
        }
    }

    /// The placeholder that names this binding ([`credential_placeholder`]).
    pub fn placeholder(&self) -> String {
        credential_placeholder(&self.name)
    }

    /// Does this binding authorise attaching its value to a request for `url`? `Err` names why not
    /// (never the value). Pure; the URL is read with the client's own (WHATWG) parser, so the path
    /// compared is the normalised one (`/v1/../admin` is `/admin`).
    pub fn authorises_url(&self, url: &str) -> Result<(), String> {
        let parsed = url::Url::parse(url).map_err(|_| format!("credential `{}`: the URL does not parse", self.name))?;
        let host = match parsed.host() {
            Some(url::Host::Domain(d)) => d.to_string(),
            Some(url::Host::Ipv4(a)) => a.to_string(),
            Some(url::Host::Ipv6(a)) => a.to_string(),
            None => return Err(format!("credential `{}`: the URL names no host", self.name)),
        };
        if !host.eq_ignore_ascii_case(self.host.trim_start_matches('[').trim_end_matches(']')) {
            return Err(format!("credential `{}` is not bound to {host}", self.name));
        }
        if let Some(port) = self.port
            && parsed.port_or_known_default() != Some(port)
        {
            return Err(format!("credential `{}` is not bound to {host} on that port", self.name));
        }
        match parsed.scheme() {
            "https" => {}
            "http" if self.allow_plaintext || is_loopback_host(&parsed) => {}
            other => {
                return Err(format!(
                    "credential `{}`: refused over {other} to a non-loopback host (set allow_plaintext to permit it)",
                    self.name
                ))
            }
        }
        if let Some(prefix) = &self.path_prefix {
            let p = prefix.trim_end_matches('/');
            let path = parsed.path();
            let under = p.is_empty() || path == p || path.strip_prefix(p).is_some_and(|r| r.starts_with('/'));
            if !under {
                return Err(format!("credential `{}`: the path {path} is not under {prefix}", self.name));
            }
        }
        Ok(())
    }

    /// This binding's own rules (`GossipConfig::validate` runs them with the index and uniqueness). The
    /// message names fields and the binding, never a field's contents other than a valid name.
    pub fn validate(&self, egress: &EgressPolicy) -> Result<(), String> {
        let n = &self.name;
        // Row L's review, finding 2: no message echoes a field's contents (a value pasted into the wrong
        // field would reach a start-time log line); the name is shown only once it is a valid name.
        if n.is_empty() || !n.chars().all(is_binding_name_char) {
            return Err("its name is not a binding name (non-empty, only [A-Za-z0-9._-])".into());
        }
        let h = self.host.trim();
        let bad_host = || format!("`{n}`: host must be one host name or address as the HTTP client dials it — no scheme, path, port (set `port`) or leading '.'");
        if h.is_empty() || h != self.host || h.contains(['/', '@', '?', '#', ' ', '\\']) || h.starts_with('.') {
            return Err(bad_host());
        }
        if host_of_url(&format!("http://{h}/")).is_none_or(|parsed| !parsed.eq_ignore_ascii_case(h.trim_start_matches('[').trim_end_matches(']'))) {
            return Err(bad_host());
        }
        // Row L's review, finding 3: on loopback every port is a different local process — possibly
        // another user's — so the host name alone names no recipient. A loopback binding names its port.
        // (Pinning to the port of the first use was the alternative; it makes what a binding authorises
        // depend on which request came first, which no operator wrote and no replay can see.)
        // The rule is on what the host *is*, not how it is spelled (the re-review: `localhost.`, an
        // IPv4-mapped loopback and the unspecified addresses all reach this host): any `localhost` name,
        // trailing dot or not, and **any IP literal** — an address names a machine, not a service, and
        // enumerating which addresses are this machine is the spelling game this rule must not play.
        if self.port.is_none() && host_needs_port(h) {
            return Err(format!("`{n}`: a loopback host or an IP address needs `port` — each port is a different process"));
        }
        if self.port == Some(0) {
            return Err(format!("`{n}`: port 0 names no endpoint"));
        }
        if let Some(p) = &self.path_prefix
            && !p.starts_with('/')
        {
            return Err(format!("`{n}`: path_prefix must start with '/'"));
        }
        match (self.form, &self.header, &self.username) {
            (CredentialForm::Header, Some(hd), None) => {
                if hd.is_empty() || !hd.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) {
                    return Err(format!("`{n}`: header is not a header name"));
                }
            }
            (CredentialForm::Header, None, _) => return Err(format!("`{n}`: form = \"header\" needs header = \"<name>\"")),
            (CredentialForm::Basic, None, Some(u)) => {
                if u.contains(':') || u.chars().any(char::is_control) {
                    return Err(format!("`{n}`: a basic username holds no ':' and no control character"));
                }
            }
            (CredentialForm::Basic, _, None) => return Err(format!("`{n}`: form = \"basic\" needs username = \"<user>\"")),
            (CredentialForm::Bearer, None, None) => {}
            (form, _, _) => {
                return Err(format!("`{n}`: header is for form = \"header\" and username for form = \"basic\", not {form:?}"))
            }
        }
        match (&self.value_env, &self.value_file) {
            (Some(v), None) if !v.trim().is_empty() => {}
            (None, Some(f)) if !f.as_os_str().is_empty() => {}
            (Some(_), Some(_)) => return Err(format!("`{n}`: set one of value_env or value_file, not both")),
            _ => return Err(format!("`{n}`: name where the value comes from — value_env = \"VAR\" or value_file = \"/path\"")),
        }
        // A binding to a host the allow-list denies could never be used: a contradiction, refused here
        // rather than discovered as a refused request (the OIDC rule's shape, `lifecycle.rs`).
        if !egress.permits_host(h) {
            return Err(format!("`{n}`: egress.allow_hosts does not permit the bound host"));
        }
        Ok(())
    }
}

/// `localhost` in any spelling (case, a trailing dot, a `*.localhost` name — RFC 6761 reserves them all
/// for this host) or any IP literal: hosts a credential binding must pin to a port.
fn host_needs_port(h: &str) -> bool {
    let t = h.trim_end_matches('.').to_ascii_lowercase();
    t == "localhost" || t.ends_with(".localhost") || t.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>().is_ok()
}

fn is_loopback_host(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

/// `GOSSIP_EGRESS_CREDENTIALS` — credential bindings from the environment ([`CredentialBinding`]).
/// Entries separated by `;`, fields by `|`:
/// `name|host[/path-prefix]|form|source[|plaintext]` — `form` is `bearer`, `header:<name>` or
/// `basic:<username>`; `source` is `env:<VAR>` or `file:<path>`; a fifth field `plaintext` sets
/// `allow_plaintext`. Example: `openai|api.openai.com/v1|bearer|file:/run/secrets/openai`.
/// The variable names **where** each value is, never a value. A malformed entry refuses the whole
/// variable, and the variable replaces the TOML's bindings.
pub fn parse_egress_credentials_env(v: &str) -> Result<Vec<CredentialBinding>, GossipError> {
    // Row L's review, finding 2: an entry is named by its index (and its name, once that is a valid
    // binding name), never echoed — a value pasted into the wrong field would reach a start-time log.
    // By index alone (the re-review): a secret pasted into the name field is a valid-looking name.
    let bad = |i: usize, _name: &str, why: &str| GossipError::InvalidField {
        field:  "egress_credentials",
        reason: format!("GOSSIP_EGRESS_CREDENTIALS entry {i}: {why} (`name|host[:port][/prefix]|form|env:VAR or file:/path[|plaintext]`)"),
    };
    let mut out = Vec::new();
    for (i, entry) in v.split(';').map(str::trim).filter(|e| !e.is_empty()).enumerate() {
        let parts: Vec<&str> = entry.split('|').map(str::trim).collect();
        let name = parts[0];
        if !(4..=5).contains(&parts.len()) {
            return Err(bad(i, name, "needs four or five fields"));
        }
        let (authority, path_prefix) = match parts[1].find('/') {
            Some(at) => (&parts[1][..at], Some(parts[1][at..].to_string())),
            None => (parts[1], None),
        };
        let (host, port) = if authority.starts_with('[') {
            match authority.find(']') {
                Some(end) => (&authority[..=end], &authority[end + 1..]),
                None => return Err(bad(i, name, "an IPv6 host is written [addr]")),
            }
        } else {
            match authority.rsplit_once(':') {
                Some((h, _)) => (h, &authority[h.len()..]),
                None => (authority, ""),
            }
        };
        let port = match port.strip_prefix(':') {
            None if port.is_empty() => None,
            Some(p) => Some(p.parse::<u16>().map_err(|_| bad(i, name, "the port is not a number"))?),
            None => return Err(bad(i, name, "the host is followed by something other than :port")),
        };
        let (form, header, username) = match parts[2].split_once(':') {
            None if parts[2] == "bearer" => (CredentialForm::Bearer, None, None),
            Some(("header", h)) => (CredentialForm::Header, Some(h.to_string()), None),
            Some(("basic", u)) => (CredentialForm::Basic, None, Some(u.to_string())),
            _ => return Err(bad(i, name, "form is bearer, header:<name> or basic:<username>")),
        };
        let (value_env, value_file) = match parts[3].split_once(':') {
            Some(("env", var)) => (Some(var.to_string()), None),
            Some(("file", path)) => (None, Some(PathBuf::from(path))),
            _ => return Err(bad(i, name, "source is env:<VAR> or file:<path>")),
        };
        let allow_plaintext = match parts.get(4) {
            None => false,
            Some(&"plaintext") => true,
            Some(_) => return Err(bad(i, name, "the fifth field, if present, is `plaintext`")),
        };
        out.push(CredentialBinding {
            name: name.to_string(),
            host: host.to_string(),
            path_prefix,
            form,
            header,
            username,
            value_env,
            value_file,
            allow_plaintext,
            port,
        });
    }
    Ok(out)
}

/// Every binding's own rules ([`CredentialBinding::validate`]) and their names unique — what
/// `GossipConfig::validate` and `EgressCredentials::load` both run. A refusal names the binding by
/// index (`egress_credentials[i]`) and by name once that is valid, never a field's contents.
pub fn validate_credential_bindings(bindings: &[CredentialBinding], egress: &EgressPolicy) -> Result<(), GossipError> {
    let mut seen = std::collections::HashSet::new();
    for (i, b) in bindings.iter().enumerate() {
        b.validate(egress).map_err(|why| GossipError::InvalidField { field: "egress_credentials", reason: format!("[{i}] {why}") })?;
        if !seen.insert(b.name.as_str()) {
            return Err(GossipError::InvalidField {
                field:  "egress_credentials",
                reason: format!("[{i}] `{}`: two bindings share the name — a placeholder must name one", b.name),
            });
        }
    }
    Ok(())
}

/// The default [`McpBridgeConfig::probe_interval_secs`]: how often a declared bridge asks its server for its tools.
pub const DEFAULT_MCP_BRIDGE_PROBE_SECS: u64 = 15;
/// The largest [`McpBridgeConfig::probe_interval_secs`] `validate()` accepts: an hour.
pub const MAX_MCP_BRIDGE_PROBE_SECS: u64 = 3_600;

fn default_mcp_bridge_probe_secs() -> u64 { DEFAULT_MCP_BRIDGE_PROBE_SECS }

/// A **declared MCP bridge** (`[[mcp_bridge]]`): an external MCP server whose tools this node bridges into the
/// `tools/` namespace at `start()`, and keeps bridged — the configuration form of `connect_mcp_server` (`mycelium`,
/// feature `gateway`). The node keeps the door: a bridged call passes the gateway's auth, `mcp:invoke` scope and action
/// preflight, and the provider check, exactly as a call to a server bridged in code does; the server only does the
/// work. In TOML:
///
/// ```toml
/// [[mcp_bridge]]
/// url = "http://127.0.0.1:8500/mcp"
/// credential = "docs-mcp"          # optional: an [[egress_credentials]] binding's name — never a value
/// probe_interval_secs = 15         # optional: how often the node asks the server for its tools
/// ```
///
/// `validate()` refuses, by index (`mcp_bridge[i]`) and never by a field's contents: a URL that is not `http(s)` with a
/// host, or that carries a user or password (a credential is a binding, never part of the file's URL); a URL whose host
/// `egress.allow_hosts` does not permit; a `credential` that names no `[[egress_credentials]]` binding, or a binding
/// that would not attach to this URL; a `probe_interval_secs` outside `1..=3600`; two entries with one URL. An unknown
/// key is refused at load (`deny_unknown_fields`). A build without `gateway` refuses the section at `start()`.
///
/// `#[non_exhaustive]`: outside this crate, build one with [`McpBridgeConfig::new`] and assign what differs.
///
/// ```
/// let mut b = mycelium_core::config::McpBridgeConfig::new("http://127.0.0.1:8500/mcp");
/// b.credential = Some("docs-mcp".into());
/// # let _ = b;
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct McpBridgeConfig {
    /// The server's MCP endpoint (`http://` or `https://`). The node posts `initialize`, `tools/list` and each
    /// forwarded `tools/call` here, under the egress allow-list (this URL and every redirect hop).
    pub url: String,
    /// The **name** of an `[[egress_credentials]]` binding (post-360 plan row L) the node attaches to every request it
    /// sends this server — the handshake, the tool list, each forward and each cancel notice. The binding says which
    /// header, which form and where the value is read from (`value_env` / `value_file`, once at `start()`); the value
    /// is held only in the egress gate. `None` (default): the requests carry no credential.
    #[serde(default)]
    pub credential: Option<String>,
    /// How often, in seconds, the node asks the server for its tools while it is bridged: a failed answer withdraws the
    /// bridged tools and re-bridges with backoff; a changed list re-bridges at once. `1..=3600`, default 15.
    #[serde(default = "default_mcp_bridge_probe_secs")]
    pub probe_interval_secs: u64,
}

impl McpBridgeConfig {
    /// A bridge to `url`, with no credential and the default probe interval.
    pub fn new(url: impl Into<String>) -> Self {
        Self { url: url.into(), credential: None, probe_interval_secs: DEFAULT_MCP_BRIDGE_PROBE_SECS }
    }
}

/// Every `[[mcp_bridge]]`'s rules ([`McpBridgeConfig`]) — what `GossipConfig::validate` runs. A refusal names the
/// entry by index and says which rule; it never echoes the URL's path or query, or the `credential` string (a value
/// pasted there would otherwise reach a start-time log line — the rule `validate_credential_bindings` keeps).
pub fn validate_mcp_bridges(
    bridges: &[McpBridgeConfig],
    egress: &EgressPolicy,
    bindings: &[CredentialBinding],
) -> Result<(), GossipError> {
    let refuse = |i: usize, why: String| GossipError::InvalidField { field: "mcp_bridge", reason: format!("[{i}] {why}") };
    for (i, b) in bridges.iter().enumerate() {
        let parsed = url::Url::parse(&b.url).map_err(|_| refuse(i, "the url does not parse as a URL".into()))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(refuse(i, "the url's scheme must be http or https — an MCP bridge speaks Streamable HTTP".into()));
        }
        let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
            return Err(refuse(i, "the url names no host".into()));
        };
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(refuse(
                i,
                "the url carries a user or password; a credential is never written in the url — declare an \
                 [[egress_credentials]] binding and name it in `credential`"
                    .into(),
            ));
        }
        if !egress.permits_url(&b.url) {
            return Err(refuse(
                i,
                format!(
                    "egress.allow_hosts does not permit the url's host `{host}`, so the bridge could reach nothing — add \
                     the host to egress.allow_hosts or remove the bridge"
                ),
            ));
        }
        if let Some(name) = &b.credential {
            let Some(binding) = bindings.iter().find(|c| &c.name == name) else {
                return Err(refuse(i, "`credential` names no [[egress_credentials]] binding on this node".into()));
            };
            binding
                .authorises_url(&b.url)
                .map_err(|why| refuse(i, format!("{why} — every request to this bridge would be refused at the egress gate")))?;
        }
        if !(1..=MAX_MCP_BRIDGE_PROBE_SECS).contains(&b.probe_interval_secs) {
            return Err(refuse(i, format!("probe_interval_secs must be 1..={MAX_MCP_BRIDGE_PROBE_SECS}")));
        }
        // One server however its URL is spelled (#905's review, 6): scheme and host lowercased, the default port
        // elided, the query and fragment dropped — the parser's own normal form.
        let same = |u: &str| url::Url::parse(u).ok().map(|mut u| { u.set_query(None); u.set_fragment(None); u.to_string() });
        let this = same(&b.url);
        if let Some(j) = bridges[..i].iter().position(|o| same(&o.url) == this) {
            return Err(refuse(i, format!("the same url as mcp_bridge[{j}] — a node bridges one server once")));
        }
    }
    Ok(())
}

/// The host a URL names, read **the way the HTTP client reads it** — the WHATWG parser (`url`) that
/// reqwest uses — so the host the egress gate allows is the host the client dials.
///
/// The hand-rolled parser this replaces split the authority on `/?#` and took what followed the
/// last `@`. The WHATWG parser treats a backslash as `/` in an http(s) authority, strips tabs and
/// newlines, and maps IDNA forms, so the two disagreed: `http://evil.example\@allowed.example/`
/// was gated as `allowed.example` and dialled as `evil.example`, with no redirect needed
/// (realignment repairs R4). A string with no `://` is read as `http://…`, so a bare `host:port`
/// still yields its host. An IPv6 literal is returned without brackets. `None` when the parser
/// rejects the URL or it names no host — denied under a non-empty allow-list.
///
/// **What this is not:** resolution. The gate compares names; an allowed name that resolves to an
/// address the operator meant to deny is not caught here.
pub fn host_of_url(url: &str) -> Option<String> {
    let parsed = if url.contains("://") {
        url::Url::parse(url)
    } else {
        url::Url::parse(&format!("http://{url}"))
    }
    .ok()?;
    match parsed.host()? {
        url::Host::Domain(d) if !d.is_empty() => Some(d.to_string()),
        url::Host::Domain(_) => None,
        url::Host::Ipv4(a) => Some(a.to_string()),
        url::Host::Ipv6(a) => Some(a.to_string()),
    }
}

/// Controls if and how a node persists its KV store to local disk.
///
/// Set `GossipConfig::persistence` to `Some(PersistenceConfig::new(path))` to opt in.
/// `None` (the default) keeps the current in-memory-only behaviour.
///
/// Data is stored under `{base_path}/{node_id}/kv/`, giving collision-free layout
/// when multiple nodes run on the same machine.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `PersistenceConfig::new(base_path)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PersistenceConfig {
    /// Root directory for persistence files.
    /// Actual data lives under `{base_path}/{node_id}/kv/`.
    pub base_path: PathBuf,

    /// Controls `fdatasync` behaviour on WAL appends.
    ///
    /// Does not affect snapshot writes — snapshots always `fdatasync` before
    /// the atomic rename regardless of this setting.
    #[serde(default)]
    pub sync_mode: SyncMode,

    /// Trigger a snapshot when the WAL reaches this many entries.
    /// Prevents unbounded WAL growth. Default: `10_000`.
    #[serde(default = "default_snapshot_wal_threshold")]
    pub snapshot_wal_threshold: usize,

    /// Also trigger a snapshot on this timer interval (seconds). Default: `300`.
    #[serde(default = "default_snapshot_interval_secs")]
    pub snapshot_interval_secs: u64,

    /// What `start()` does when `snapshot.bin` or `wal.bin` is **unreadable** — corrupt, or
    /// undecryptable with the configured cipher (a torn WAL tail is a crash's signature, not this).
    /// Default [`OnUnreadable::Refuse`]: the node does not start, naming the file and the byte. With
    /// [`OnUnreadable::Quarantine`] the unreadable files are moved aside (never deleted, never
    /// compacted over) and the node starts from what was readable — an operator's explicit choice,
    /// since a fleet peer re-fills the rest by anti-entropy. **It then takes part in no vote under its name, for good**: what it
    /// promised and accepted was in those files, and no peer can give it back.
    #[serde(default)]
    pub on_unreadable: OnUnreadable,
}

impl PersistenceConfig {
    /// Persistence under `base_path`, everything else as a `[persistence]` table naming only that key has it.
    ///
    /// **Writes are then [`SyncMode::Async`]: the last ones can be lost on a power failure**, though acknowledged.
    /// Assign `sync_mode = SyncMode::Flush` where an acknowledged write must survive one.
    pub fn new(base_path: impl Into<PathBuf>) -> Self {
        Self {
            base_path: base_path.into(),
            sync_mode: SyncMode::default(),
            snapshot_wal_threshold: default_snapshot_wal_threshold(),
            snapshot_interval_secs: default_snapshot_interval_secs(),
            on_unreadable: OnUnreadable::default(),
        }
    }
}

/// What a node does with persisted state it cannot read at start (`persist.replay`, plan §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnUnreadable {
    /// Refuse to start, naming the file and the offset. The default: nothing is compacted over.
    #[default]
    Refuse,
    /// Move `snapshot.bin` / `wal.bin` aside as `*.unreadable-N` and start from what was readable;
    /// the files stay for a human. The fleet re-fills the rest by anti-entropy. The node votes no more under its name
    /// (`GossipAgent::votes_withheld`): to have a voter in its place, retire it and take in a new node under a new name.
    Quarantine,
}

fn default_snapshot_wal_threshold() -> usize { 10_000 }
fn default_snapshot_interval_secs()  -> u64  { 300 }

/// Controls how aggressively WAL appends are flushed to durable storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SyncMode {
    /// `fdatasync` after every WAL append. Safest; ~1 ms overhead per write on SSD.
    Flush,
    /// OS-buffered writes. Fast; last few writes may be lost on power failure.
    #[default]
    Async,
    /// No explicit sync. For development and tests only.
    Os,
}

/// Enforcement strength for a [`GroupTopologyPolicy`].
///
/// **Soft**: topology is a preference for fan-out scoring and leader selection
/// but never gates a quorum. Quorums commit as long as the active-member count
/// is met — diversity, if any, emerges from preference.
///
/// **Hard**: quorum commit requires the policy's diversity condition to be met.
/// When the condition is not met, `ConsensusEngine::propose` returns
/// `ConsensusResult::TopologyUnsatisfied` — never silently degrades. The caller
/// decides whether to wait, retry, or surface an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TopologyEnforcement {
    #[default]
    Soft,
    Hard,
}

/// How a group's quorum must be distributed across `LocalityPath` levels.
///
/// `prefer_shared_depth` is parsed and type-checked but **read by nothing** (not built): it biases neither
/// fan-out nor leader selection, so a `Soft` policy has no effect. `spread_depth` + `spread_min_distinct`
/// define the diversity gate evaluated when `enforcement = Hard`.
///
/// Validation: when `enforcement = Hard`, `spread_depth` must be `Some` and
/// `spread_min_distinct` must be `>= 2`.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `GroupTopologyPolicy::default()` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct GroupTopologyPolicy {
    pub prefer_shared_depth: usize,
    pub spread_depth:        Option<usize>,
    pub spread_min_distinct: usize,
    pub enforcement:         TopologyEnforcement,
}

impl Default for GroupTopologyPolicy {
    fn default() -> Self {
        Self {
            prefer_shared_depth: 0,
            spread_depth:        None,
            spread_min_distinct: 1,
            enforcement:         TopologyEnforcement::Soft,
        }
    }
}

/// Integer floor-sqrt (`⌊√n⌋`), used by `GossipConfig::derive_unset` to size
/// `ping_peer_sample_size`. No float cast — exact and clippy-clean.
pub(crate) fn integer_sqrt(n: usize) -> usize {
    if n < 2 { return n; }
    let mut x = n;
    let mut y = x.div_ceil(2);
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Floor for auto-resolved [`GossipConfig::gossip_fanout`]: clusters of this many
/// known peers or fewer keep a connection to every peer (effectively full mesh),
/// so small clusters and unit tests are unaffected by partial-mesh bounding.
pub const AUTO_FANOUT_FLOOR: usize = 8;

/// Resolve the effective outbound fan-out for a node that currently knows
/// `known_count` peers (excluding itself), given the configured `gossip_fanout`
/// (`0` = auto) and an optional `max_active_connections` hard ceiling (`0` = none).
///
/// Auto fan-out is `2·⌈log2(known_count)⌉` floored at [`AUTO_FANOUT_FLOOR`]; the
/// result is always capped at `known_count` (can't connect to peers you don't know)
/// and at `max_active_connections` when that is non-zero.
pub fn resolved_fanout(gossip_fanout: usize, max_active_connections: usize, known_count: usize) -> usize {
    let mut k = if gossip_fanout > 0 {
        gossip_fanout
    } else {
        // ⌈log2(n)⌉ via bit length; n.max(1) keeps log defined at 0/1.
        let n = known_count.max(1);
        let ceil_log2 = (usize::BITS - (n - 1).leading_zeros()) as usize; // 0 for n=1
        (2 * ceil_log2).max(AUTO_FANOUT_FLOOR)
    };
    if max_active_connections > 0 {
        k = k.min(max_active_connections);
    }
    k.min(known_count).max(known_count.min(1)) // ≥1 when any peer is known
}

/// The membership governor's default cooldown, in health-check ticks, when
/// [`GossipConfig::membership_cooldown_secs`] is unset — the value that was an unexported
/// constant before v3 WP5 made the cooldown an explicit parameter.
pub const DEFAULT_MEMBERSHIP_COOLDOWN_TICKS: u64 = 3;

/// Default `peer_write_stall_timeout_ms` (row B; #602's round 5): 1.5 × the worst measured chunk apply.
///
/// A receiver does not read while it applies an anti-entropy chunk, and a sender cannot know the
/// receiver's `sync_mode`, so the one default covers the worst receiver: a `flush` node appending the
/// worst chunk a sender can build — ~145 000 tombstones. **Derived when that receiver synced one entry at
/// a time**, measured 2026-10-11 on a developer Mac (debug build, `worst_case_chunk_apply_with_an_fsync_wal`):
/// **760 s** (2.5 s under `async`); earlier, 329 s for 70 000 × 64 B and 41.8 s for 9 000 × 1 KiB. 1.5 × 760 s
/// = 1 140 s. Since identity-and-lifecycle §9 O11 a `flush` receiver no longer does (PR 1 batches the writer's
/// syncs; PR 2's reader queues within a bounded lead rather than awaiting each sync), so this default is
/// stale-high; it is to be re-measured and decided in its own change, and kept until then.
/// The cost: a peer that accepts and never reads parks only its own writer and its one anti-entropy
/// reply that long; shutdown and eviction interrupt it at once.
pub const PEER_WRITE_STALL_DEFAULT_MS: u64 = 1_140_000;

/// Unified configuration for all protocol components.
///
/// **Who owns each field** — the component that consumes it, the feature it needs to have any
/// effect, where an unsupported value is refused by name (or that it is not), whether a change needs
/// a restart, and its default and environment variable — is one table per field in
/// `docs/reference/configuration.md` (realignment repairs A2). Only five fields change at runtime,
/// through `HotConfig`; every other field is read once, when the agent is built.
///
/// # Construction
///
/// `#[non_exhaustive]` (critique plan CR12): outside this crate, start from `GossipConfig::default()` and assign the
/// fields you set, so a field added in a MINOR breaks no caller. A struct literal is refused, with
/// `..Default::default()` or without (`docs/guide/deprecations.md` §109).
///
/// ```
/// let mut c = mycelium_core::GossipConfig::default();
/// c.bind_port = 7946;
/// c.cluster_name = Some("microgrid".into());
/// # let _ = c;
/// ```
///
/// The same fields as a literal do not compile — the twin of the block above, so the error is the literal:
///
/// ```compile_fail
/// let c = mycelium_core::GossipConfig { bind_port: 7946, cluster_name: Some("microgrid".into()), ..Default::default() };
/// # let _ = c;
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct GossipConfig {
    /// IP address the node binds its TCP listener to.
    pub bind_address: String,
    /// **The address the others reach this node at**, where it is not `bind_address`: an IP address, with `bind_port` the node's name in
    /// the fleet ([`node_id`](Self::node_id)), the one its certificate is issued for. `None` (default): `bind_address`. Required where
    /// that is `0.0.0.0` or `::`, which every machine has, so two nodes would bear one name: `start()` refuses without it.
    /// Set via `GOSSIP_ADVERTISE_ADDRESS`.
    #[serde(default)]
    pub advertise_address: Option<String>,
    /// TCP port the node listens on. Must be non-zero.
    pub bind_port: u16,
    /// **Optional cluster / environment name** (e.g. `"prod-eu"`, `"staging"`). Purely a label for
    /// *operator* disambiguation across multiple Mycelium environments — it has **no effect on
    /// gossip, identity, or membership** (a node is still identified by its `node_id`). When set it
    /// is surfaced on `GET /stats` (`cluster_name`), as a `cluster` label on every `/metrics` series,
    /// and (when the AgentFacts lens is mounted) in the federation document — so one Prometheus /
    /// Grafana can tell `prod-eu` from `staging` without external bookkeeping. `None` (default) =
    /// unlabelled. Set via `GOSSIP_CLUSTER_NAME`.
    pub cluster_name: Option<String>,
    /// Peers to connect to on startup for initial cluster discovery.
    pub bootstrap_peers: Vec<NodeId>,
    /// Window (seconds) used to compute seen-set and tombstone retention cutoffs.
    /// Raise this if your network can be partitioned for longer than the default.
    pub propagation_window_secs: u64,
    /// How often (seconds) the health monitor sends pings and evicts silent peers.
    ///
    /// × [`peer_eviction_intervals`](Self::peer_eviction_intervals) is also the **anti-entropy resync window** (#927):
    /// a node pulls state once per window (under SWIM from every forwarding member, without it from one in turn), and a
    /// write a peer dropped on the way in is repaired about one window after a pull that is answered. A larger product
    /// delays that repair. The window is taken from this static value at start, not from a live retune.
    pub health_check_interval_secs: u64,
    /// Membership-governor **cooldown** (seconds): after this node joins or leaves a governed
    /// group, how long it holds before rolling again for that group (v3 contracts axis item 4's
    /// standalone honesty fix, WP5). `None` (default) = **3 × `health_check_interval_secs`**, the
    /// value that was previously an unexported constant; set it explicitly to bound oscillation
    /// independently of the ping cadence. Clamped to at least `1`. **Not** altered by live timing
    /// intents (`sys/govern/timing/`): the cooldown is a stated parameter of the governor, read at
    /// start — a change needs a restart, and says so. Env: `GOSSIP_MEMBERSHIP_COOLDOWN_SECS`.
    #[serde(default)]
    pub membership_cooldown_secs: Option<u64>,
    /// Initial TTL applied to locally-originated gossip messages.
    /// Each hop decrements this by one; a message with TTL 1 is not forwarded.
    pub default_ttl: u8,
    /// Maximum number of concurrent inbound TCP connections. A connection past it is refused. When the last eighth of it is
    /// taken (one slot at least), the connection idle longest among those that carried nothing but calls to this node is
    /// closed, so that callers cannot keep its members out (`crate::bounds::InboundLinks`). The
    /// accept path is bounded against **silent and slow** connections (`handshake_timeout_ms`,
    /// `inbound_idle_timeout_secs`, `peer_read_stall_timeout_ms`, `peer_min_rate_bytes_per_sec`); a
    /// connection that **keeps talking** holds its slot — on a plaintext mesh an attacker can hold the
    /// slots it got from free permits. Mitigations: mTLS (a non-member fails the handshake within
    /// `handshake_timeout_ms`) and the opt-in `max_connections_per_source`.
    pub max_connections: usize,
    /// Opt-in cap on concurrent inbound connections **per source IP address** (#602's round 4) — with
    /// mTLS, the mitigation for an attacker that keeps talking on the slots it got from free permits.
    /// It keys the **exact** address, so an IPv6 host varying its low 64 bits counts as many sources.
    /// `0` (the default) = no cap: a NAT or a host running several nodes shares one address.
    /// Env: `GOSSIP_MAX_CONNECTIONS_PER_SOURCE`.
    ///
    /// **With the control lane** ([`control_lane`](Self::control_lane), on by default since 2.41) a peer
    /// may hold **two** connections to this node while its lane is open — its data connection and its lane:
    /// from a control frame, or (a gateway minting `call:` mandates) from the dispatch of a cancellable call to
    /// this node, until 30 s after the lane's last frame, or 30–60 s after the last such dispatch (#952). A cap here must allow 2 per node behind one source address, or those peers set
    /// `control_lane = false`: the cap is on the receiver and the switch on the sender. Under a cap that
    /// is too low a peer's lane is refused in its handshake (and not tried again for 300 s) and its control
    /// frames go by the shared path only. **The bound on a data reconnect:** a lane opens only while the
    /// peer's data writer is connected or absent, and yields when the data writer is not connected, within
    /// a quarter of the reconnect backoff — before a refused writer's retry. So under a cap of 1 a lane
    /// opened while the peer had no data writer (or an exited one) can cost **each** new data writer one
    /// refused connect and one reconnect backoff (`reconnect_backoff_secs`, jittered) of dropped frames;
    /// at `reconnect_backoff_secs = 0`, retries within the 50 ms tick instead.
    pub max_connections_per_source: usize,
    /// **The control lane** (B1, `docs/design/control-lane.md`): a second connection per peer, opened
    /// lazily and idle-evicted like a data writer, that carries a copy of each frame of the closed set of
    /// control kinds (`mycelium_core::control_lane::CONTROL_KINDS`: `sys.call-cancel.v1` and its reply),
    /// so a control frame never waits behind gossip in this node's writer or the peer's connection reader.
    /// The copy is additive — every frame also goes by the shared path — so `false` loses only the
    /// speed-up. `true` (the default) costs one more inbound connection at a peer, against its
    /// `max_connections` and `max_connections_per_source`, while the lane is open — from a control frame, or from
    /// a gateway's dispatch of a cancellable call to that peer (#952), until 30 s after its last frame, or 30–60 s after the
    /// last such dispatch. A switch on the
    /// **sender**; a receiver serves a lane like any connection. Env: `GOSSIP_CONTROL_LANE`
    /// (`true`/`false`/`1`/`0`).
    pub control_lane: bool,
    /// Depth of each per-peer outbound MPSC channel (a ring buffer, not a semaphore).
    /// **When full, gossip frames are silently dropped** — the failure is indistinguishable
    /// from network packet loss unless `system_stats().dropped_frames` is monitored.
    ///
    /// Size this to handle the maximum burst that can arrive before a slow peer drains
    /// its channel. For a cluster of N agents writing one KV entry per tick with epidemic
    /// fan-out F, budget at least `N × F` per peer-writer (the intermediate node that
    /// happens to forward the most messages in one generation). The default of 1024
    /// covers that budget at the default fan-out of 4 up to N = 256 agents; bulk-write
    /// bursts (thousands of keys in one window) still want 4096+ — both scale tests
    /// recorded drops at smaller depths (M2 Run-21). Memory is allocated per in-flight
    /// frame, not up front, so a deeper channel costs nothing while idle.
    pub writer_channel_depth: usize,
    /// Maximum number of peers each gossip shard will forward to simultaneously.
    ///
    /// Bootstrap peers are always included regardless of this limit. Peers discovered
    /// via the health monitor are added up to this cap. Setting this to
    /// `bootstrap_peers.len()` keeps the gossip topology fixed at the bootstrap mesh
    /// while still allowing the health monitor to run at its natural interval for failure
    /// detection.
    ///
    /// Default: `i64::MAX as usize` (no effective cap — all discovered peers are forwarded to).
    pub max_forwarding_peers: usize,
    /// How long (seconds) to wait before retrying after a failed connection attempt or
    /// write error to a peer. Must be in `[1, 300]`. At the minimum, one reconnect attempt
    /// is made per second per dead peer. Increase on large clusters to avoid a connect
    /// storm after a network partition. While the backoff is active a write to the peer is dropped,
    /// counted, and repaired by anti-entropy, so values above a few seconds slow convergence. A frame
    /// addressed to the peer (a request, a reply, a vote, an anti-entropy request or answer) dials again
    /// all the same: after about 100 ms, and at growing gaps up to about a second while nothing answers;
    /// two to three seconds after a refused handshake.
    pub reconnect_backoff_secs: u64,
    /// Capacity of each sharded gossip worker channel. There are `gossip_shards`
    /// independent channels, each with this depth. `set`/`delete` return `false`
    /// when the target shard's channel is full. Increase if your workload produces
    /// bursts of writes faster than the gossip workers can drain them.
    pub gossip_channel_capacity: usize,
    /// **How long an awaited local write waits for room in a gossip shard's queue** (#1152), in milliseconds: the receipt
    /// writes, `set_async` / `delete_async`, a consensus record and an awaited signal, once the shard's queue
    /// ([`gossip_channel_capacity`](Self::gossip_channel_capacity)) is full. Past it the frame is dropped and counted
    /// (`dropped_frames`): a receipt says `queued_for_gossip: false` and anti-entropy carries the value; a signal is lost,
    /// as one emitted without waiting already is. A shard only hands frames to writers, so a wait this long means its task
    /// has stopped or the process has no CPU. Default `2_000`; `validate()` refuses `0` and anything above
    /// [`LOCAL_WAIT_TIMEOUT_CAP_MS`]. Set via `GOSSIP_GOSSIP_ROOM_TIMEOUT_MS`.
    #[serde(default = "default_gossip_room_timeout_ms")]
    pub gossip_room_timeout_ms: u64,
    /// **How long a write waits for its own node's log to answer** (#1152), in milliseconds: room in the write-ahead log's
    /// queue and its acknowledgement together — under `sync_mode = "Flush"`, and for a record that must be synced, the
    /// `fdatasync` included. Past it the durability is **unknown** (`LocalDurability::Unknown`, `"unknown"` over HTTP),
    /// neither durable nor failed: the log keeps the record and may still write it. A write that required the sync is
    /// refused, and a consensus acceptor does not answer. The clients' own timeouts must be longer than this and
    /// [`gossip_room_timeout_ms`](Self::gossip_room_timeout_ms) together, or a slow disk reads as a lost request.
    /// Read only with [`persistence`](Self::persistence). Default `5_000`; `validate()` refuses `0` and anything above
    /// [`LOCAL_WAIT_TIMEOUT_CAP_MS`]. Set via `GOSSIP_WAL_ACK_TIMEOUT_MS`.
    #[serde(default = "default_wal_ack_timeout_ms")]
    pub wal_ack_timeout_ms: u64,
    /// **How long the evidence journal waits for its disk to acknowledge a record** (#1160), in milliseconds. Past it the
    /// record's fate is unknown: under `EvidenceProfile::Strict` the action is refused `evidence_not_recorded`, under
    /// `Lenient` it proceeds and says so. The profile decides that; this decides only how slow a disk may be. A caller of
    /// an enforcing provider must wait longer than this, and a gateway's own dispatch waits 30 s, so keep it below that. A
    /// permit's record waits for the sync under way and for its own, so a disk may take a little under half of this for a sync; more than
    /// 256 records ahead of it add one sync for each 256.
    /// Applied to the journal when it is attached (`with_evidence_journal`, or `[authority]`); the other node-local
    /// journals keep 5 s. Default `5_000`; `validate()` refuses `0` and anything above [`LOCAL_WAIT_TIMEOUT_CAP_MS`].
    /// Set via `GOSSIP_EVIDENCE_ACK_TIMEOUT_MS`.
    #[serde(default = "default_evidence_ack_timeout_ms")]
    pub evidence_ack_timeout_ms: u64,
    /// **How many refusals of one presenter are recorded in a minute** (#1079), at a gateway, all its doors together. Past it a
    /// refusal is answered as usual and counted by presenter, not recorded in the evidence journal and the audit chain. The
    /// presenter is who sent the request; callers without an identity are one. A permit and an execution are always recorded, and
    /// a provider's refusals are not under this bound. `0`: no bound. Default `600`. Set via
    /// `GOSSIP_EVIDENCE_REFUSALS_PER_MINUTE`.
    #[serde(default = "default_evidence_refusals_per_minute")]
    pub evidence_refusals_per_minute: u32,
    /// Maximum number of nonce entries in the seen-set before graduated eviction
    /// kicks in, at each GC tick; none goes within 60 s. Each entry takes ~70 bytes.
    /// At twice this, and never below 4 194 304, connections are not read until there is room.
    ///
    /// Both Data (`set`/`delete`) and Signal (`emit`) nonces share this budget.
    /// High signal rates (e.g. health probes from many agents) can compete with Data
    /// nonces for capacity. Raise proportionally when both layers are active.
    pub max_seen_entries: usize,
    /// Number of consecutive health-check intervals a peer can be silent before eviction.
    /// Default: 3 (evict after 3 missed pings).
    ///
    /// × [`health_check_interval_secs`](Self::health_check_interval_secs) is also the anti-entropy resync window
    /// (#927), so a larger value delays the repair of a write a peer dropped on the way in.
    pub peer_eviction_intervals: u64,
    /// Number of independent gossip worker shards (each is one tokio task + one channel).
    /// Defaults to logical CPU count, capped at 16. Raise for very high write rates on
    /// many-core machines.
    pub gossip_shards: usize,
    /// When `true`, received gossip keys are interned in a process-wide pool so all
    /// inbound connection handlers share a single `Arc<str>` allocation per distinct key.
    /// Effective for workloads with a bounded key set; set to `false` for workloads with
    /// an unbounded key space (e.g. per-request UUIDs as keys) to prevent pool growth.
    pub intern_keys: bool,
    /// Maximum number of distinct keys held in the process-wide intern pool.
    /// When the pool reaches this limit, new keys bypass interning — they are returned as
    /// their own `Arc<str>` without being inserted into the pool. This bounds pool memory
    /// without disabling interning entirely for the keys already present.
    ///
    /// `0` = no limit (default). Only meaningful when `intern_keys = true`.
    pub intern_max_keys: usize,
    /// Number of peer addresses sampled into each outbound Ping's `known_peers` list.
    /// Controls both topology-discovery speed and Ping message size. In clusters with
    /// more than `ping_peer_sample_size` peers, each Ping carries a random subset so
    /// every node gradually learns the full topology over several rounds. Raise on
    /// large clusters (> 100 nodes) where convergence speed matters.
    pub ping_peer_sample_size: usize,
    /// TCP accept-queue (backlog) depth for inbound listener sockets. The OS silently
    /// drops SYN packets when the queue is full. Raise if you observe connection
    /// timeouts during cluster restarts or large fan-in connection bursts.
    pub tcp_accept_backlog: u32,
    /// Maximum number of peers this node will track in its peer table.
    ///
    /// Bootstrap peers are always retained. Peers discovered via piggybacked `known_peers`
    /// lists in Ping messages are only added when the table has fewer than `max_peers`
    /// entries. Raise when running large dynamic clusters; lower when the gossip topology
    /// should be fixed (e.g. grid demos where unbounded discovery causes O(N²) connections).
    ///
    /// Default: `i64::MAX as usize` (no effective cap — all discovered peers are tracked).
    pub max_peers: usize,
    /// Hard ceiling on this node's **active set** — the peers it forwards gossip to (and, with
    /// SWIM off, pings), whose writers it keeps warm. It caps the fan-out `k`
    /// ([`resolved_fanout`]); it is not a cap on every outbound connection.
    ///
    /// **Outside the cap**, among them: writers the connection handler spawns to a peer that
    /// spoke first (`mycelium_core::connection`) — the ping-back to a new sender (or, with SWIM
    /// off, to a connection's first `Ping`), the anti-entropy pull it sends a new sender, and the
    /// `StateResponse` answering a `StateRequest`; with SWIM off, the health monitor's start-up
    /// hello and pull to each bootstrap peer and its pull to a bootstrap peer that reappears; and
    /// pins (`connect_peer`), control lanes, electorate routes, the links this node opens to call a member
    /// outside the set, and those on which it asks up to three members for a route
    /// ([`route_ask`](crate::route_ask)). Such a writer to a peer outside
    /// the active set idle-closes after `writer_idle_timeout_secs`. Inbound connections are
    /// bounded by `max_connections`, not here.
    ///
    /// Without a ceiling the fan-out is [`gossip_fanout`](Self::gossip_fanout)'s (auto by
    /// default: full mesh up to [`AUTO_FANOUT_FLOOR`] peers, `2·⌈log2 N⌉` beyond). Gossip still
    /// propagates cluster-wide because Ping messages carry piggybacked peer lists. For a cluster
    /// of N nodes with K active peers per node, gossip diameter ≈ log(N)/log(K), which stays
    /// below 4 for K=12 up to thousands of nodes.
    ///
    /// Recommended: 12–20 for clusters of 20+ nodes.
    /// `0` = no ceiling (default — the fan-out alone decides).
    ///
    /// Set via `GOSSIP_MAX_ACTIVE_CONNECTIONS`.
    pub max_active_connections: usize,
    /// Target size of each node's **active set** — the peers it forwards gossip to (and, with
    /// SWIM off, pings), the partial-mesh degree (WS-B M4). Only their writers stay warm; the
    /// rest idle-close (see `writer_idle_timeout_secs`), though writers outside the set still open
    /// (see [`max_active_connections`](Self::max_active_connections)). Gossip still reaches the
    /// whole cluster because membership is gossiped (SWIM, or Ping's piggybacked peer lists with
    /// it off), inbound connections are bounded only by `max_connections`, and
    /// Individual/Signal/consensus frames fall back to multi-hop flooding (only
    /// *admission* is scoped). For N nodes at fan-out `k`, the gossip diameter is
    /// ≈ log(N)/log(k), which stays small.
    ///
    /// - `0` = **auto** (default): `k ≈ 2·⌈log2 N⌉`, floored at [`AUTO_FANOUT_FLOOR`]
    ///   and capped at the known-peer count — so clusters of ≤ `AUTO_FANOUT_FLOOR`
    ///   nodes stay effectively full-mesh and only larger clusters are bounded.
    /// - `> 0` = a fixed fan-out `k`.
    ///
    /// `max_active_connections`, when set, is an additional hard ceiling on top of this.
    /// Set via `GOSSIP_FANOUT`.
    pub gossip_fanout: usize,
    /// Enable the SWIM-style UDP failure detector (WS-B M5). **Default `true`** (WS-B M5
    /// Stage-4 cutover — G1 flat `seed_established` + G3 50-worker resilience both green over
    /// Docker). The node binds a UDP socket (see `swim_udp_port`) and runs the SWIM transport
    /// for liveness/heartbeats — connection-free probing that does not consume Docker-bridge
    /// iptables FORWARD / conntrack entries, lifting the O(N²) connection ceiling. TCP is
    /// retained for anti-entropy and Data/Signal delivery. Set `false` (via
    /// `GOSSIP_SWIM_FAILURE_DETECTOR=0`) to fall back to the legacy TCP-ping liveness path.
    ///
    /// **Rolling-upgrade caveat:** SWIM owns liveness when on (the failure detector evicts a
    /// peer that fails direct+indirect UDP probes). A SWIM-on node probing a SWIM-*off* node
    /// (no UDP listener) will mark it Dead. So do **not** mix SWIM-on and SWIM-off nodes in one
    /// cluster — flip the whole cluster together (or pin `=0` during a staged upgrade until all
    /// nodes are on the new binary, then restart into SWIM-on).
    pub swim_failure_detector: bool,
    /// UDP port for the SWIM failure detector. `None` (default) binds the **same port
    /// number as `bind_port`** on a separate UDP socket — the SWIM/`memberlist`
    /// convention (one port to open in firewalls for both protocols). Set an explicit
    /// port only when TCP/UDP must be separated. Ignored unless `swim_failure_detector`
    /// is set. Set via `GOSSIP_SWIM_UDP_PORT`.
    pub swim_udp_port: Option<u16>,
    /// SWIM protocol period in milliseconds — how often the prober picks a random peer
    /// to probe (WS-B M5 Stage 2). Default `500`. Set via `GOSSIP_SWIM_PROBE_INTERVAL_MS`.
    pub swim_probe_interval_ms: u64,
    /// SWIM direct-probe timeout in milliseconds: how long to wait for a direct `Ack`
    /// before falling back to indirect probing. Default `300`. Set via
    /// `GOSSIP_SWIM_PROBE_TIMEOUT_MS`.
    ///
    /// **Stretched by local health** (identity-and-lifecycle §9 O15, #868): a node whose own timers run
    /// late multiplies this by its local health multiplier, 1 to 4 (`SystemStats::swim_local_health_multiplier`;
    /// [`crate::swim_health`]). Half of this value is also the lateness a timer of the prober's may show
    /// before it counts against local health.
    pub swim_probe_timeout_ms: u64,
    /// Number of random relay peers asked to probe the target on our behalf when a direct
    /// probe times out (SWIM indirect probe `k`). Default `3`. Set via `GOSSIP_SWIM_INDIRECT_PROBES`.
    pub swim_indirect_probes: usize,
    /// Number of membership updates piggybacked on each `Ping`/`Ack` (SWIM gossip fan-out,
    /// WS-B M5 Stage 3) — bounded so datagrams stay under the MTU. Default `12`. Set via
    /// `GOSSIP_SWIM_GOSSIP_UPDATES`. With the detector on, `validate()` refuses fewer than `2` (ER37): half the
    /// slots go to the most recent changes and half to random members, and one slot leaves the random half empty.
    pub swim_gossip_updates: usize,
    /// Milliseconds a member may stay `Suspect` before being promoted to `Dead` and evicted
    /// if no refutation arrives (SWIM suspicion timeout). Default `4000`. Set via
    /// `GOSSIP_SWIM_SUSPICION_TIMEOUT_MS`.
    ///
    /// **Stretched by local health, and held by traffic** (identity-and-lifecycle §9 O15, #868): the
    /// timeout is multiplied by the node's local health multiplier (1 to 4), and a suspect from which a
    /// frame was read within that window is not promoted. A peer that is really gone is declared `Dead`
    /// within `4 × this + swim_probe_interval_ms + 8 × swim_probe_timeout_ms` of the later of its
    /// suspicion and its last frame (18.9 s at the defaults; [`crate::swim_health`]).
    pub swim_suspicion_timeout_ms: u64,
    /// Seconds of inactivity after which a peer writer closes its TCP connection.
    ///
    /// Inactivity counts from the writer's last activity (#867): the end of its last write or
    /// failed connect, or the last frame it took. A writer that has been draining a long
    /// backlog to a slow peer is not idle the moment its queue empties.
    ///
    /// The connection is re-established transparently on the next frame destined for that
    /// peer, so this is invisible to callers. Idle writer tasks consume a file descriptor
    /// and a tokio task for every peer ever contacted; setting a timeout bounds that cost
    /// in clusters that churn or where many peers are only occasionally active.
    ///
    /// `0` = no timeout (writers stay connected indefinitely). Default `30` s
    /// (WS-B M4): with partial-mesh fan-out, writers to peers a node no longer
    /// actively pings must close for the connection count to actually drop —
    /// otherwise an anti-entropy one-shot or a dropped-fan-out peer would pin a TCP
    /// socket forever. 30 s comfortably exceeds the 10 s default health-check
    /// interval, so actively-pinged (fan-out) writers stay warm while idle ones close.
    pub writer_idle_timeout_secs: u64,
    /// Milliseconds a connection may take to become useful. **The gateway** (`http_port`; external review
    /// 2026-10-31, row R5) reads it three ways: the TLS handshake under `gateway_tls` within this bound; then
    /// the request's preface within it — on HTTP/1 the first byte, on HTTP/2 the 24-byte preface and the
    /// next frame's header; and on HTTP/2, the keep-alive PING's interval and timeout, **each at least 1 s**
    /// whatever this says. A miss closes the connection and returns its `gateway_max_connections` permit.
    /// At the 600 000 ms maximum a silent client holds a permit up to 20 min — 10 for the handshake, 10 for
    /// the preface — and an HTTP/2 client that stops answering up to 20 min past its last activity (an
    /// interval, then a timeout); an HTTP/1 client between requests 30 s whatever this says (hyper's
    /// header-read bound). **A gossip connection**, in both directions (row B,
    /// post-360 hardening, 2026-10-10). **Inbound:** the TLS handshake, then the first byte of the
    /// first frame, must each arrive within this bound, or the socket is closed and its
    /// `max_connections` permit returned — before this bound `max_connections` idle sockets that never
    /// spoke held every permit forever. The rest of that frame is under the progress bound
    /// (`peer_read_stall_timeout_ms`, `peer_min_rate_bytes_per_sec`), not this one: a large first frame on
    /// a slow link is read however long it takes while it keeps moving (#602's review, finding 1).
    /// **Outbound:** the writer's TCP connect plus its TLS handshake; past it the attempt fails like a
    /// refused connect (reconnect backoff).
    ///
    /// Validated `1..=600_000`. Default `10_000`. Env: `GOSSIP_HANDSHAKE_TIMEOUT_MS`.
    pub handshake_timeout_ms: u64,
    /// Seconds an established inbound gossip connection may stay silent before this node closes it
    /// (row B). The peer's writer reconnects on its next frame. Bounds how long a socket that spoke
    /// once can hold a `max_connections` permit.
    ///
    /// Must exceed the fleet's `writer_idle_timeout_secs` (validated when both are non-zero): a peer
    /// writer closes its own idle connection first, so a healthy link never meets this bound — a
    /// connection the *reader* closes costs the writer's next frame. `0` = never close (the
    /// pre-2.32 behaviour). Default `300`. Env: `GOSSIP_INBOUND_IDLE_TIMEOUT_SECS`.
    pub inbound_idle_timeout_secs: u64,
    /// Milliseconds a frame being **received** may go without a byte arriving (row B; #602's review
    /// and re-review). Armed from a frame's first byte to its last — never while the link is idle
    /// between frames, and never while this node applies what it read — so it measures the remote
    /// sender alone. Past it the connection is closed (`SystemStats::inbound_frames_stalled`): a peer
    /// that sends one byte and stops holds its `max_connections` permit this long and no longer.
    /// Validated `1..=3_600_000`. Default `60_000`. Env: `GOSSIP_PEER_READ_STALL_TIMEOUT_MS`.
    pub peer_read_stall_timeout_ms: u64,
    /// See [`PEER_WRITE_STALL_DEFAULT_MS`] for the default and the measurement behind it.
    /// Validated `1..=3_600_000`. Env: `GOSSIP_PEER_WRITE_STALL_TIMEOUT_MS`.
    pub peer_write_stall_timeout_ms: u64,
    /// A bandwidth floor, bytes per second, on frames being **received**: once
    /// `peer_read_stall_timeout_ms` has passed since a frame started, it must have moved at least
    /// `floor × (elapsed − peer_read_stall_timeout_ms)` bytes. **Default `1024` (on)**; `0` disables it.
    /// It is per connection, so a joiner bootstrapping from N peers over one link needs N × floor of it
    /// — 8 senders need ~66 kbit/s at the default (the first default, 8 KiB/s, cut every sender to a
    /// joiner whose 512 kbit/s link eight peers shared: 8 000 B/s each, under 8 192). It closes a trickle
    /// inside a frame — a byte per read-stall window, which the no-progress bound alone lets hold a
    /// socket indefinitely. Not applied to writes: a sender cannot tell a slow link from a receiver
    /// applying what it read. Env: `GOSSIP_PEER_MIN_RATE_BYTES_PER_SEC`.
    pub peer_min_rate_bytes_per_sec: u64,
    /// When `true`, gossip shards apply scope-aware forwarding for Signal frames:
    /// Group-scoped signals are forwarded only to known group members (plus up to
    /// `epidemic_extra_peers` random non-members for epidemic coverage), and
    /// Individual-scoped signals are forwarded only to the target peer. Cluster-scoped signals
    /// and Data frames are always broadcast to all targets regardless of this setting.
    ///
    /// Requires that group membership be published to the KV store (via `join_group`)
    /// so shards can determine the member set. Defaults to `true`. Set to `false` to
    /// revert to pre-v0.2 broadcast forwarding (all signals fan out to all peers
    /// regardless of group scope), which may be useful for debugging topology issues.
    pub group_aware_forwarding: bool,

    /// Number of random non-member peers added to Group-scoped signal fan-out when
    /// `group_aware_forwarding = true`. These extra hops give epidemic coverage to
    /// nodes that are not in the group's member set, ensuring signals reach the full
    /// cluster over time even for narrow groups.
    ///
    /// Tune to cluster size: 3 is appropriate for clusters of up to ~100 nodes.
    /// Raise to 5–7 on very large clusters (> 1 000 nodes) where 3 hops may be
    /// insufficient for timely convergence; lower to 1–2 on small clusters (< 10
    /// nodes) where 3 random peers may flood non-members unnecessarily.
    ///
    /// Default: `3`.
    pub epidemic_extra_peers: usize,
    /// Hard cap on the one-shot startup jitter before the first health-check ping (ms).
    ///
    /// Jitter prevents a thundering herd when many nodes start simultaneously. The default
    /// (`0`) uses `[0, health_check_interval_secs × 500)` ms — up to half the interval,
    /// spreading a cluster's first pings across a full period. Set to a small value (e.g.
    /// `50`) in test configurations to reduce stabilisation delays without removing jitter
    /// entirely.
    pub health_check_max_jitter_ms: u64,

    /// Evaporation window (seconds) for pheromone trail entries written by
    /// `manage_opacity`.
    ///
    /// `suggest_leader`, `peer_load`,
    /// and `peer_load_rx` treat entries older than this as
    /// transparent (unloaded). Raise when nodes can be unreachable for longer than the default
    /// before their pheromone entries should be considered stale.
    ///
    /// Use `GossipAgent::signal_window` to read this as a `Duration` — prefer that over
    /// the `SENDER_LOG_WINDOW` compile-time constant in
    /// application code.
    ///
    /// Default: 600 (10 minutes).
    pub signal_window_secs: u64,

    /// Enable causal delivery ordering for signals emitted via
    /// `emit_ordered`.
    ///
    /// When `true`, received signals that carry an `hlc_seq` timestamp are
    /// buffered in a per-`(sender, kind)` min-heap and delivered in ascending
    /// HLC order. Signals without `hlc_seq` (unordered `emit`) bypass the
    /// buffer entirely — zero cost to existing callers.
    ///
    /// When `false` (the default), `hlc_seq` is ignored and all signals are
    /// delivered immediately in arrival order.
    pub signal_ordered_delivery: bool,

    /// Maximum time (ms) a signal may be held in the reorder buffer waiting
    /// for earlier signals to arrive. After this deadline the signal is
    /// delivered regardless of gaps. Only relevant when
    /// `signal_ordered_delivery = true`.
    ///
    /// Default: 500.
    pub signal_reorder_max_hold_ms: u64,

    /// Maximum number of buffered signals per `(sender, kind)` pair before a
    /// forced flush (delivered in HLC order). Prevents unbounded growth if a
    /// sender emits many ordered signals faster than the buffer can drain.
    /// Only relevant when `signal_ordered_delivery = true`.
    ///
    /// Default: 64.
    pub signal_reorder_max_depth: usize,

    /// Maximum number of **live** (non-tombstone) entries in the KV store.
    ///
    /// When the live count reaches this limit, new live writes are silently dropped.
    /// Tombstone writes (deletes) are always accepted — they reduce the live count.
    /// `0` = unlimited (default).
    ///
    /// **Trade-off**: a cap prevents unbounded memory growth in workloads with high key
    /// cardinality, but silently discards writes once the limit is hit. Monitor
    /// `system_stats().store_entries` to detect saturation and raise the limit before
    /// it becomes active in production.
    ///
    /// **Capability gossip overhead:** each call to
    /// `advertise_capability` writes one KV
    /// entry that is re-asserted on every `interval` tick and gossiped to all peers on
    /// each reassertion. With many capabilities per node, gossip bandwidth scales as
    /// `capabilities_per_node × peers × reassertion_rate`. As a practical guideline,
    /// keep per-node capability count below **200** for clusters of up to ~100 peers
    /// on a default 30 s interval; above this threshold consider increasing the interval
    /// or grouping fine-grained capabilities under a single coarser entry.
    pub max_store_entries: usize,

    /// Bound on how far ahead of the local wall clock a *remote* HLC stamp
    /// may pull this node's clock, in milliseconds. `0` disables the bound.
    ///
    /// The gateway caller envelope's freshness check (`gateway_caller::verify`) reads it too: an envelope
    /// may be up to 300 s plus this old and this far ahead; with `0`, 300 s old and 300 s ahead.
    ///
    /// Set via `GOSSIP_MAX_CLOCK_DRIFT_MS`. Default **300 000** (5 minutes).
    ///
    /// `Hlc::observe` clamps remote physical time to `wall_now + this bound`
    /// (rate-limited `warn!` when it engages). Without the bound, one peer
    /// with a far-future clock drags every node's HLC forward irrecoverably
    /// and read-side evaporation — the substrate's failure detector — is
    /// silently suspended for the full drift duration. Keep the bound well
    /// above your real clock-sync error (NTP keeps clusters within
    /// milliseconds; 5 minutes is generous) but far below any capability
    /// `refresh_interval` you rely on for failover latency.
    pub max_clock_drift_ms: u64,

    /// Hierarchical locality address for this node, coarse → fine.
    ///
    /// Typical: `["eu-west-1", "az-1a", "rack-14"]`. Segments are opaque strings;
    /// the protocol never interprets values, only equality at each level. Empty
    /// (the default) means "unspecified" — the node shares zero locality with any
    /// peer, and topology-aware features degrade to a no-op for that node.
    ///
    /// Written to `cap/{node_id}/locality/self` at startup; tombstoned at shutdown. Other nodes read
    /// that record to rank this node in the `_with_locality` resolve and wiring calls and to order
    /// the extra non-member peers of a group-scoped frame. The Hard topology gate does **not** read
    /// it: it counts the locality each voter puts in its own `VoteForValue`, which this field also
    /// supplies (`docs/features/locality.md`).
    pub locality_path: Vec<String>,

    /// Per-group topology policy. Looked up by group name when constructing a
    /// consensus engine. Absent entries default to no policy (Soft enforcement,
    /// no diversity gate).
    ///
    /// **The only policy the gate reads.** A `CapabilityGroupDef.topology_policy` is carried
    /// with the group definition but never reaches the gate (not built). Both doors read this map by
    /// group name: the in-process `group_propose` and the gateway's group proposals
    /// (`overlay_make_engine`; `docs/features/locality.md`, `deprecations.md` §224).
    pub topology_policies: HashMap<String, GroupTopologyPolicy>,

    /// TCP port for the embedded HTTP server (Layer 3 gateway).
    ///
    /// `None` (the default) disables the HTTP server entirely — existing deployments
    /// are unaffected unless this is set. When set, the server binds on startup and
    /// provides `/health`, `/stats`, and `/signals/{kind}` (SSE) endpoints, and will
    /// serve the MCP bridge and language gateway in Layer 4.
    ///
    /// Must be non-zero and must differ from `bind_port`. Requires the `gateway` crate feature: a
    /// build without it refuses to start with this set (2.25.0), rather than run no gateway and still
    /// advertise the port.
    pub http_port: Option<u16>,

    /// Bind address for the embedded HTTP server.
    ///
    /// Defaults to `"127.0.0.1"` (loopback only). Set to `"0.0.0.0"` to accept
    /// connections on all interfaces. Only meaningful when `http_port` is `Some`. Must be an IP
    /// literal (`validate()`); a **non-loopback** address (anything outside `127.0.0.0/8` and `::1`,
    /// including `0.0.0.0` and `::`) needs a gateway credential, or `start()` refuses — see
    /// [`gateway_allow_unauthenticated`](Self::gateway_allow_unauthenticated).
    pub http_addr: String,

    /// Native server-side TLS for the HTTP gateway. `None` (default) = plaintext HTTP.
    /// See [`GatewayTlsConfig`]. Only meaningful when `http_port` is `Some`. Requires the `tls` and
    /// `gateway` crate features: a build without either refuses to start with this set, rather than
    /// serve plaintext or nothing.
    pub gateway_tls: Option<GatewayTlsConfig>,

    /// Local KV persistence configuration.
    ///
    /// `None` (the default) keeps the current in-memory-only behaviour — no files
    /// are written and a restart loses all KV state. Set to `Some(PersistenceConfig
    /// { base_path, .. })` to enable an append-only WAL and periodic snapshots.
    ///
    /// Each node writes under `{base_path}/{node_id}/kv/`, so multiple nodes on
    /// the same machine never collide. If the directory cannot be created at startup, `start()`
    /// refuses with `InvalidField { field: "persistence" }` (2.24.0; it used to run in memory).
    pub persistence: Option<PersistenceConfig>,

    /// Timeout (seconds) for the HTTP fetch issued by `bulk_serve` when a target
    /// node retrieves a staged bulk payload from the caller's HTTP endpoint.
    ///
    /// If the caller's HTTP server does not respond within this window the
    /// `bulk_serve` handler logs a warning and discards the in-flight call,
    /// preventing orphaned tasks from accumulating when a caller is unreachable.
    ///
    /// Default: `30`.
    pub bulk_fetch_timeout_secs: u64,

    /// Maximum number of concurrent per-request handler tasks spawned by `bulk_serve`.
    ///
    /// Each incoming bulk signal spawns one background task to fetch-and-respond.
    /// Without a cap, a flood of bulk signals could exhaust Tokio's task budget.
    /// When the concurrency limit is reached, new bulk signals are dropped and a
    /// warning is logged.
    ///
    /// `0` = unlimited (not recommended in production).
    ///
    /// Default: `64`.
    pub max_concurrent_bulk_handlers: usize,

    /// The largest bulk payload this node stages as a caller or fetches as a responder, in bytes
    /// (external review 2026-10-31, R7). A fetch is refused when the peer's `Content-Length`
    /// exceeds it, and abandoned as soon as the bytes read exceed it when no length is sent — the
    /// body is never collected past the cap. A `bulk_call` with a larger payload is refused before
    /// anything is staged (`BulkError::PayloadTooLarge`). Each in-flight fetch holds up to this
    /// much in memory, and the fetched bytes stay held while the handler runs on them; so while
    /// `max_concurrent_bulk_handlers` is non-zero a responder's worst case is that many × this. At
    /// `0` (unlimited, and the limit is retunable on a live node) there is no such bound.
    ///
    /// `validate()` refuses `0` and anything above 16 GiB. Env `GOSSIP_MAX_BULK_PAYLOAD_BYTES`.
    ///
    /// Default: `67_108_864` (64 MiB).
    pub max_bulk_payload_bytes: u64,

    /// Maximum number of gossip frames accepted per second from a single peer.
    ///
    /// Frames that exceed this rate are silently dropped and a warning is logged.
    /// The counter resets every second on a per-connection basis, so a brief burst
    /// is allowed once per window.
    ///
    /// This is a first-line defence against a malicious or misbehaving peer
    /// flooding the inbound processing pipeline. Set conservatively high enough
    /// that legitimate traffic is never dropped; a small cluster under normal load
    /// generates fewer than 200 fps per connection.
    ///
    /// `0` = unlimited (default — use only in trusted-network environments or tests).
    ///
    /// Set via `GOSSIP_MAX_INBOUND_FRAMES_PER_SEC`.
    pub max_inbound_frames_per_sec: u64,

    /// **Cluster-wide distributed rate-limiting** (WS-C / M7) — *shared observation, local
    /// decision*. When `true`, each node publishes its observed per-peer inbound frame rate to a
    /// short-TTL `sys/rate/{observer}/{sender}` namespace, and a decider task sums the aggregate
    /// across all observers; a sender whose aggregate exceeds `rate_aggregate_threshold_fps` is
    /// **locally** throttled by every node it touches (a fair-share budget = threshold ÷ observers),
    /// never a cluster-wide eviction verdict. Off (`false`) by default — pure per-peer limiting,
    /// zero overhead. Catches a sender that floods many peers at once (each under its per-peer
    /// limit, but caught by the aggregate). Set via `GOSSIP_RATE_OBSERVATION`.
    pub rate_observation_enabled: bool,

    /// How often, in seconds, this node notes other nodes' audit streams in its own (`compliance`): the seq and hash it saw, and
    /// when. **It is the stretch of a node's audit log that nobody but the node can vouch for after its key is stolen.** Default 21600,
    /// six hours. `0`: this node writes no notes; others still note its stream. At least 600.
    /// Set via `GOSSIP_AUDIT_WITNESS_SECS`.
    pub audit_witness_secs: u64,

    /// The aggregate (summed-across-observers) inbound frame-rate threshold above which M7 throttles
    /// a sender. `0` with `rate_observation_enabled` picks a default of `8 × max_inbound_frames_per_sec`
    /// (or `8000` if that is unset). Set via `GOSSIP_RATE_AGGREGATE_THRESHOLD_FPS`.
    pub rate_aggregate_threshold_fps: u64,

    /// **Emergent-condition detectors** (Legible Emergence, Phase 1) — *coordinator-free
    /// diagnosability*. When `true`, a node-local detector loop reads the gossiped fleet soft-state
    /// this node already holds and surfaces **emergent-stratum** pathologies (starting with
    /// governed-group conflict — governor intent vs observed `grp/` membership) on `GET /stats`,
    /// alongside a `view_confidence` header (this is a *per-node best-effort estimate*, not fleet
    /// ground truth). No collector, no fan-out — a local KV scan. Off (`false`) by default: no
    /// detector loop, zero overhead. Detection-not-prevention: it *names* pathologies, never
    /// corrects them. Set via `GOSSIP_EMERGENT_DETECTORS`. Design:
    /// `docs/design/legible-emergence-taxonomy.md`.
    pub emergent_detectors_enabled: bool,

    /// Optional bearer token that protects the language-bridge gateway endpoints.
    ///
    /// When set, every request to a `/gateway/**` path must include the header:
    /// ```text
    /// Authorization: Bearer <token>
    /// ```
    /// Requests without this header — or with the wrong token — receive `401 Unauthorized`.
    ///
    /// The probe endpoints (`/health`, `/ready`, `/stats`, `/metrics`) and the
    /// nonce-capability `/bulk/{id}` are always public regardless of this setting,
    /// so load-balancer probes keep working without credentials. **Everything else
    /// requires the bearer once it is set** — `/gateway/*` and, since 2026-09-05, the
    /// node-level `/mcp`, `/signals/{kind}` and `/consensus/{slot}` (an MCP client
    /// must send `Authorization: Bearer …`; scoped tokens need `mcp:invoke` /
    /// `mesh:read` / `consensus:read` — see `docs/operations/rbac.md`).
    ///
    /// `None` (the default) leaves the gateway unauthenticated — permitted only for
    /// loopback-only deployments (`http_addr = "127.0.0.1"`, below). Set to `Some(token)`
    /// when the HTTP port is exposed beyond localhost.
    ///
    /// Can also be set via the `GOSSIP_GATEWAY_AUTH_TOKEN` environment variable.
    ///
    /// A gateway that binds a **non-loopback** `http_addr` (`0.0.0.0`, `::`, a LAN
    /// address) with no credential model — no token, no token table, no `[oidc]` — refuses to start
    /// (`InvalidField { field: "http_addr" }`) unless
    /// [`gateway_allow_unauthenticated`](Self::gateway_allow_unauthenticated) is set. An empty or
    /// whitespace-only token is not a credential for that check.
    pub gateway_auth_token: Option<String>,

    /// **The explicit insecure opt-in**: serve a gateway on a non-loopback `http_addr` with no
    /// credential model. Default `false` — such a node refuses to start, naming `http_addr`. Set it
    /// only where something in front of the port is the boundary (a private Docker network, a
    /// demo); `start()` then warns once, and the guarantee `gw.exposed_closed` reads
    /// `not_configured` (so `secure-single-domain` refuses the node). Inert on a loopback address or
    /// when a credential is configured, except for `/a2a`, which no credential closes: without an action evaluator it is
    /// served beyond loopback only with this set. Set via `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED`
    /// (`true`/`false`/`1`/`0`/`yes`/`no`; any other value is refused).
    #[serde(default)]
    pub gateway_allow_unauthenticated: bool,

    /// **Serve the Agent-to-Agent protocol, opt-in**: mount the AgentCard
    /// (`/.well-known/agent-card.json`) and `POST /a2a` on this node's gateway at `start()`, as an
    /// embedder's `with_a2a()` does — the switch for a node built from configuration alone, such as
    /// the published `mycelium` binary. Default `false`: nothing A2A is served. It needs a build
    /// with mycelium's `a2a` feature — `start()` refuses it by name in one without (it would be
    /// accepted and ignored) — and an `http_port`, which `validate()` requires. `/a2a` admits an
    /// absent bearer as anonymous and drops a present one's scopes, so a token does not gate it: only
    /// an action evaluator does (`[authority]`, or `with_action_evaluator` in code), and `start()`
    /// refuses it without one on a non-loopback `http_addr`, unless
    /// [`gateway_allow_unauthenticated`](Self::gateway_allow_unauthenticated) is set, and warns on loopback (guarantee
    /// `a2a.admission`). Set via
    /// `GOSSIP_GATEWAY_A2A` (`true`/`false`/`1`/`0`/`yes`/`no`; any other value is refused).
    #[serde(default)]
    pub gateway_a2a: bool,

    /// **The skill an `/a2a` message that names none reaches**, from configuration: `"ns/name"`, as
    /// an embedder's `with_a2a_default_skill(ns, name)` sets it in code. A stock A2A client (the
    /// `a2a-sdk`, Strands Agents) sends a message and never `metadata.skillId`; without a default such
    /// a message is refused `-32602`. A message that names a skill still reaches that skill. Default
    /// unset. `ns` and `name` must each be one key segment, as a capability's are; `start()` refuses
    /// by name a value that is not, one set where `/a2a` is not served (neither `gateway_a2a` nor
    /// `with_a2a()`), one beside a different default set in code, and any value in a build without
    /// mycelium's `a2a` feature — it would be accepted and do nothing. The default is a name, not a
    /// grant: the call runs the same doors as a named skill. Set via `GOSSIP_GATEWAY_A2A_DEFAULT_SKILL`
    /// (trimmed; a blank value is refused rather than read as unset).
    #[serde(default)]
    pub gateway_a2a_default_skill: Option<String>,

    /// **Cross-origin reads from a browser, opt-in** (adopter-surface Y3, D28). The exact origins
    /// (`scheme://host[:port]`, `http` or `https`, no path) a browser page may read this gateway's
    /// **read-only routes** from — the list is `CORS_READ_PATHS` in the gateway (`src/agent/http/cors.rs`)
    /// and `docs/operations/observability.md` § The Ops Console, `GET`/`HEAD` only, never a write, a
    /// stream or a call. Empty (the default) means no `Access-Control-Allow-Origin` is ever answered, so a page
    /// on another origin cannot read the gateway's answers. A listed origin is answered with itself
    /// (never `*`), `Vary: Origin`, and a preflight that admits `Authorization`, so the bearer still
    /// decides what the page may read — the setting widens *who may read in a browser*, never *what
    /// a caller is allowed*. `*`, `null` and an origin with a path, query or credentials are refused
    /// by `validate()`, as is a non-empty list with no `http_port`. Set via
    /// `GOSSIP_GATEWAY_CORS_ORIGINS` (comma-separated; blank = none).
    #[serde(default)]
    pub gateway_cors_origins: Vec<String>,
    /// **Who may remove a member from the fleet**: the keys whose [`MemberRemoval`](crate::tls::standing::MemberRemoval)s this
    /// node takes, each as `pair:` and the key's id, which `mycelium authority keygen` prints. Every node lists the same.
    /// Empty (the default): this node removes nobody. Read at the start, so a change needs a restart; a key dropped from the
    /// list takes every removal it signed with it. `validate()` refuses what is no such id, among it a node's own key
    /// (`member:…`), an id listed twice, and a list without `[tls]`. Set via `GOSSIP_MEMBERSHIP_AUTHORITIES`, separated by commas.
    #[serde(default)]
    pub membership_authorities: Vec<String>,
    /// **Who may say which roles a provider of a capability needs**: as
    /// [`membership_authorities`](Self::membership_authorities), for
    /// [`CapabilityPolicy`](crate::tls::standing::CapabilityPolicy). Empty (the default): this node applies no policy, whatever
    /// the shared store holds, and counts it. Set via `GOSSIP_CAPABILITY_AUTHORITIES`.
    #[serde(default)]
    pub capability_authorities: Vec<String>,

    /// Maximum number of connections the **gateway** (`http_port`) serves at once — its own bound,
    /// separate from the gossip listener's `max_connections` (external review 2026-10-31, F5, row R5).
    /// A connection takes a permit when it is accepted and returns it when it closes; at the bound the
    /// gateway stops accepting, so a further connection waits in the listen backlog until one closes. A
    /// connection in its TLS handshake (under `gateway_tls`) or before its preface — on HTTP/2 the
    /// 24-byte preface and the next frame's header — holds its permit at most `handshake_timeout_ms`; an
    /// HTTP/1 connection between requests at most 30 s (hyper's header-read bound); an HTTP/2 connection
    /// with no request until a keep-alive PING goes unanswered — the PING's interval and timeout are each
    /// `handshake_timeout_ms`, at least 1 s, so a dead HTTP/2 peer holds its permit at most
    /// max(2 × `handshake_timeout_ms`, 2 s) past its last activity. A connection that **keeps talking** holds its permit, as on
    /// the gossip listener, and so does a long-running stream: enough of them fill the cap, and then
    /// `/health` and `/ready` wait with every other request (no slot is reserved for them). Validated
    /// `1..=65535`. Default `1024`. Env: `GOSSIP_GATEWAY_MAX_CONNECTIONS`.
    pub gateway_max_connections: usize,

    /// OAuth2-style scoped gateway tokens (`compliance` feature).
    ///
    /// Each [`GatewayToken`] maps a bearer token to a set of `resource:verb`
    /// scopes; gateway routes require a scope and admit a token holding it (or
    /// the `"*"` wildcard). Enforced only under the `compliance` feature — when
    /// the feature is off this list is ignored and the legacy single-token model
    /// (`gateway_auth_token`) applies unchanged. Public routes (`/health`,
    /// `/ready`, `/stats`, `/metrics`, the descriptor path) are never scope-gated.
    ///
    /// Default: empty. A `gateway_auth_token` set alongside an empty list keeps
    /// today's behaviour (one token, full access).
    #[serde(default)]
    pub gateway_scoped_tokens: Vec<GatewayToken>,

    /// Named scoped gateway tokens (`compliance`): like [`gateway_scoped_tokens`](Self::gateway_scoped_tokens)
    /// but each carries a stable `name`, so its caller principal is `token:{issuer}/{name}` rather than a
    /// list position. Prefer these; positional tokens are kept for compatibility.
    #[serde(default)]
    pub gateway_named_tokens: Vec<GatewayNamedToken>,

    /// **Consent principals' authority** (identity-and-lifecycle I7, A; `gateway` + `tls`): which
    /// `consent:{issuer}/{name}` principals' signed grant decisions hold `grant:issue` at this gateway. A consent
    /// decider is matched against this table and never against [`gateway_named_tokens`](Self::gateway_named_tokens);
    /// a service decider the reverse. Each entry's scopes are `grant:issue` or nothing — `validate()` refuses any
    /// other by name. Default: empty, so no consent principal decides. There is no environment form.
    ///
    /// Were the consent grade extension's OID provisional (`tls::CONSENT_GRADE_OID_IS_PROVISIONAL`; it is not since
    /// the registered PEN 67762) a shipped build would read no consent certificate, and `start()` refuses a non-empty
    /// table by name rather than accept a table it would never honour.
    ///
    /// Each entry also names the one grade accepted for the principal (`signed_with`, required): a decision is
    /// admitted only when the signed body, the certificate and the entry agree on it
    /// ([`GatewayConsentPrincipal`]).
    #[serde(default)]
    pub gateway_consent_principals: Vec<GatewayConsentPrincipal>,

    /// The issuing authority that qualifies every gateway-local caller principal (item 7):
    /// `token:{issuer}/…` for bearer tokens, and the `via` a provider sees. `None` (default) = this
    /// node's id, so two gateways never mint the same identity by accident. Set the **same** value on
    /// gateways that deliberately share one identity namespace (a load-balanced pair with identical
    /// token tables), and a name, not a node's address: a provider takes an issuer that is a node's id from that node alone.
    /// OIDC principals are qualified by the IdP issuer instead. Env:
    /// `GOSSIP_GATEWAY_IDENTITY_ISSUER`.
    #[serde(default)]
    pub gateway_identity_issuer: Option<String>,

    /// **The nodes that may speak for a client**: the ids of the fleet's gateways. This node takes a caller context that names a
    /// client (`token:…`, `oidc:…`, `federation:…`, `anonymous`) only from one of them, and refuses it from any other member
    /// (`not_a_named_gateway`). A node's own calls, and the clients of this node's own gateway, need no entry. `Some` of an empty
    /// list: no other node speaks for a client here. `None` (default): a node with provider enforcement on refuses as with an
    /// empty list; any other takes the call, counts it (`GET /stats` `calls_from_unnamed_gateways`) and warns. The production
    /// profiles need it set. Needs `[tls]`, without which no sender is known: refused at load otherwise. Env:
    /// `GOSSIP_GATEWAYS`, comma-separated; blank is the empty list.
    #[serde(default)]
    pub gateways: Option<Vec<NodeId>>,

    /// **Require signed identity proofs** (identity-auth Phase 3). An identity entry this node
    /// cannot authenticate is **rejected** — not merged into `peer_keys` — which closes the
    /// residual where an unsigned entry mimics a pre-Phase-2 node.
    ///
    /// **What counts as authenticated, since Phase 3b:** the **sealed** record
    /// `sys/identity-signed/{V}`, which carries the key history *and* its proof in one KV entry.
    /// The legacy `sys/identity/{V}` + `sys/identity-proof/{V}` pair is **not** accepted while this
    /// is set — not because it is invalid, but because it is *two* gossip messages, and accepting
    /// it would reopen the window described below. A peer publishing only the pair is a peer that
    /// predates the mechanism, which is what this flag has always refused.
    ///
    /// **`true` by default since post-360 plan row S** (`docs/guide/deprecations.md` §41). What it
    /// closes by default is the identity-poisoning residual rows F and Q stated: with it off, a member
    /// could garble another node's sealed record and proof and write a bare `sys/identity/{V}` key
    /// list naming its own key — a valid frame under its own signature — and every receiver merged
    /// that key into `V`'s set. It then reached the verify-only history set (forged audit history, a
    /// steered checkpoint anchor) and, for a node on a legacy certificate (no certificate record
    /// naming it, so its trusted keys are its retained set), verified live writes as `V`.
    ///
    /// **History.** It was flipped on 2026-09-23 and reverted on 2026-09-24 after an intermittent
    /// `S12 leader election … Nodes disagree on leader` in the Docker suite, which was **wrongly
    /// attributed to this flag** — every identity writer and reader lives inside the `config.tls`
    /// block, and that suite's nodes configure no TLS, so the flag was *inert* there. The hazard the
    /// revert named was real all the same: identity and proof were two `kv_set` calls, two gossip
    /// messages with no ordering between them. **Phase 3b removed it by construction** (2.14.0): the
    /// sealed record above is one KV entry, and one entry cannot arrive in two parts.
    ///
    /// **What it decides since 3.0.0** is which keys enter a node's *history* set, which audit verification reads. No key is
    /// trusted now because of an identity record, with or without it: only a certificate record gives a key trust
    /// (`docs/guide/deprecations.md` §268). `GOSSIP_REQUIRE_IDENTITY_PROOFS=0` is `false`, a strict boolean — an empty value
    /// is refused, as for `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED`.
    ///
    /// **Without `[tls]` it is inert** — no identity is published or read — and nothing warns or
    /// refuses; the guarantee report says `not_configured` with `[tls]` as what is missing.
    ///
    /// **What it does not close.** The history of a node this one has never seen is taken on first sight: a self-signed entry
    /// is accepted, because there is nothing established to chain it to. Pinned
    /// by `lib_tests::identity_proof_default::requiring_proofs_does_not_close_trust_on_first_use`,
    /// which is written to fail if that window is ever closed, so the claim here cannot rot.
    ///
    /// See `docs/operations/cert-rotation.md`.
    #[serde(default = "default_require_identity_proofs")]
    pub require_identity_proofs: bool,

    /// **Protected RPC kinds, beyond the built-in ones** (Boundary H closure plan C1). A protected
    /// kind is work that has a door of its own, where authority is checked: `mcp.invoke` (the `/mcp`
    /// route), `skill.invoke` (`/a2a`) and `llm.invoke` (`/gateway/llm/call`) are always protected.
    /// The gateway's raw routes (`rpc/call`, `scatter`, `signal/emit`, `mailbox/deliver`,
    /// `shard/emit`, `overlay/emit_reliable`) refuse a protected kind, so they cannot be used to walk
    /// around that door's checks. List any further kinds your own providers serve as protected work
    /// here. Set via `GOSSIP_PROTECTED_RPC_KINDS` (comma-separated).
    #[serde(default)]
    pub protected_rpc_kinds: Vec<String>,

    /// **Mint a `call:` mandate for each protected call this gateway dispatches** (identity-and-lifecycle I4, D-6). On,
    /// every protected call the gateway frames carries, in its envelope's second mandate slot (`cm`), a mandate the
    /// gateway issues to itself for that one call (scope `call:c{n}`, `n` the envelope's id), with its first revocation
    /// checkpoint. Before the envelope is sent the call is on this node's disk, in a journal of its own under `[persistence]`
    /// (`calls/issued.journal`), from which a restart holds it again, and the checkpoint and a signed `window` record are written
    /// under `call/{gateway}/c{n}/`. A provider registers the call's work under it, so the gateway can cancel the call. **What a
    /// cancellable rule needs** (`cancellable = true`): without a mint, an enforcing provider refuses every call such a
    /// rule permits.
    /// Default `false`. Env `GOSSIP_GATEWAY_MINT_CALL_MANDATES`.
    #[serde(default)]
    pub gateway_mint_call_mandates: bool,

    /// **The window of each minted `call:` mandate, in seconds** (I4). It bounds a call nothing can cancel — under a
    /// partition, or for a class whose drain is unbounded, the work runs to this window and no further. Default **300**,
    /// the call's own timeout. `validate()` refuses `0` and a value above [`GRANT_TTL_CAP_SECS`] (3 600), the cap a
    /// provider holds a `call:` window to. Env `GOSSIP_CALL_MANDATE_TTL_SECS`.
    #[serde(default = "default_call_mandate_ttl_secs")]
    pub call_mandate_ttl_secs: u64,

    /// **How long a gateway's cancel door waits for its own record before it answers, in milliseconds**
    /// (identity-and-lifecycle §9 O17). The `/a2a` `tasks/cancel` answer is bounded by it, counted from the request's
    /// arrival and covering the revocation's durable write and, where a send is parked, the wait for the forward's
    /// answer; past it the door answers the task as it stands marked `metadata.mycelium.cancel = "delivery_unknown"`,
    /// and the write runs on to its apply. The dispatch-side revokes (a call cancelled before it was sent, a call not
    /// sent) are bounded by it too. Default **5 000**, a setting of its own beside [`Self::evidence_ack_timeout_ms`]. `validate()`
    /// refuses `0` and a value above 300 000 (the default call window). Env `GOSSIP_CANCEL_ANSWER_TIMEOUT_MS`.
    #[serde(default = "default_cancel_answer_timeout_ms")]
    pub cancel_answer_timeout_ms: u64,

    /// **How long a `call:` mandate's records are kept past the end of its window, in seconds** (I4, D-5): its
    /// checkpoint and its `window` record are collected no earlier than the window's end + 2·skew + this, so a
    /// provider still draining a cancelled call can read why. Default **300**. Env `GOSSIP_MAX_DRAIN_SECS`.
    #[serde(default = "default_max_drain_secs")]
    pub max_drain_secs: u64,

    /// **How long a grant's records under `grant/` are kept, in seconds from the grant's issue** (I4, D-5) — the
    /// request, the issued grant, its checkpoints, its revocation, its `consumed` and its use markers and releases.
    /// Never below the grant's window + 2·skew, whatever this says. Default **604 800** (7 days). `validate()` refuses a
    /// value below [`GRANT_TTL_CAP_SECS`], the longest window a grant is issued for. Env `GOSSIP_GRANT_RETENTION_SECS`.
    #[serde(default = "default_grant_retention_secs")]
    pub grant_retention_secs: u64,

    /// **Run the collector of the `call/` and `grant/` key families on this node** (I4, D-5). Off by default: until it
    /// is on, nothing is deleted — `max_drain_secs` and `grant_retention_secs` are read only by it. On, each minute this
    /// node deletes the `call/` records past their window + 2·skew + `max_drain_secs` and the `grant/` records under a
    /// verified grant past the later of its window + 2·skew and its issue + `grant_retention_secs` — its own with a
    /// tombstone, another node's only at the stamp it holds. Who may delete which records is the maintainer's open
    /// question (#794's review). Env `GOSSIP_COLLECT_EXPIRED_RECORDS`.
    #[serde(default)]
    pub collect_expired_records: bool,

    /// The confidence bound every governor applies before it counts its view as *certain enough*
    /// (item 4's control contract, `ConfidenceBound`): the stalest heard peer may be at most this
    /// old. Default **30 000 ms** — strict on purpose; an operator loosens it *on evidence*
    /// (`docs/operations/control-profiles.md` step 2). Env `GOSSIP_CONTROL_MAX_STALENESS_MS`.
    /// Until 2026-09-26 every governor hardcoded the default, so the runbook's "loosen the bound"
    /// had nothing to turn (doc-coverage run 17).
    #[serde(default = "default_control_max_staleness_ms")]
    pub control_max_staleness_ms: u64,
    /// At least this many peers must have been heard inside the window. Default **1**.
    /// Env `GOSSIP_CONTROL_MIN_PEERS_HEARD`.
    #[serde(default = "default_control_min_peers_heard")]
    pub control_min_peers_heard: usize,

    /// Domain profile (v3 item 2 PR 1). `Open` (default) is today's behaviour. `Enforced` requires
    /// TLS and refuses SWIM — see [`DomainProfile`]; `validate()` enforces it.
    pub domain_profile: DomainProfile,

    /// The **guarantee profile** this node starts under (`docs/plans/guarantees-and-rule-catalogue.md`
    /// I3). `None` is `dev`: nothing required, said loudly in the startup report. `secure-single-domain`
    /// makes `GossipAgent::start()` refuse unless every node-enforced guarantee it requires resolves
    /// `enforced` on this node — see `mycelium::SECURE_SINGLE_DOMAIN_PROFILE` for the set.
    /// `secure-multi-domain` (adopter-surface Y7) requires that set and the `fed.*` family —
    /// `mycelium::SECURE_MULTI_DOMAIN_PROFILE`. Env
    /// `GOSSIP_PROFILE`. An unknown name is refused by `validate()` ([`PROFILE_NAMES`]).
    #[serde(default)]
    pub profile: Option<String>,

    /// **A safety-sensitive proposal requires an electorate group** (post-360 plan row P2,
    /// `docs/design/consensus-electorate.md` §8). When `true`, a lock, a leader election, a consistent
    /// write — any proposal marked `ConsensusConfig::safety_sensitive`, or in the `lock/`, `leader/`,
    /// `consistent/` slot families — whose scope is not a group with an electorate declaration
    /// (`sys/govern/electorate/{group}`) is refused `ElectorateNotGoverned` before anything is sent.
    /// `false` (default) runs it as before and counts it. Resolves the guarantee `cons.safety_profile`,
    /// which `secure-single-domain` requires (rev 4 on). Env `GOSSIP_CONSENSUS_REQUIRE_ELECTORATE`.
    #[serde(default)]
    pub consensus_require_electorate: bool,

    /// **Write the electorate group each consensus acceptance is made in, and have this node's carry ballots ask
    /// for it** (critique plan CR30, `docs/design/consensus-electorate.md` §8.3). When `true`: this node's acceptor
    /// writes its durable record in the `0x05` shape — the acceptance with the group it was made in — so the group
    /// survives a restart; and a migration this node completes asks each promiser where its acceptance was made
    /// and, when every report names its group, hears only acceptances made in the successor, so a member of both
    /// electorates no longer hands the successor an acceptance its predecessor outvoted. When a report's group is
    /// unknown the carry hears every report, as before. `false` (the default; still off at 2.44.0, and no release
    /// is set for its flip: critique plan row CR30) writes the record as 2.40.0 did and carries as 2.40.0 did. Every node from 2.41.0 keeps the
    /// group in memory, **reads** both record shapes and answers the question whatever this says; a release before
    /// 2.41.0 reads a `0x05` record as no record and ignores the question, so turn it on only once every node is
    /// at 2.41.0 or later — on the node that completes the migration and on every member of both electorates —
    /// and do not downgrade below it afterwards. Env `GOSSIP_CONSENSUS_RECORD_ACCEPTANCE_GROUP`. No field-level
    /// `#[serde(default)]`: a file that does not name the key takes the struct's default, whatever it becomes.
    pub consensus_record_acceptance_group: bool,

    /// **The electorate group the cluster-scoped exclusive verbs decide in** — `distributed_lock`,
    /// `LockService`, `consistent_set`, `/gateway/overlay/lock/acquire`, `/gateway/overlay/consistent/set`
    /// and the `/gateway/overlay/log/group/subscribe` claim. `None` (default) proposes to the whole
    /// cluster, as before. A **group name, never node identities**: which nodes are in it is governance
    /// (D1). This node must be a member to propose (`NotAMember` otherwise). Env
    /// `GOSSIP_CONSENSUS_ELECTORATE`; `validate()` refuses an empty name or one with `/`.
    #[serde(default)]
    pub consensus_electorate: Option<String>,

    /// Outbound egress allow-policy (WS3). Default: empty = allow all. Set
    /// `allow_hosts` to constrain which external hosts the substrate may reach
    /// (the MCP bridge, LLM backends, probes, the federation client, OIDC, object stores,
    /// the git mirror — the first URL and every redirect hop). A node-local posture, not a
    /// coordinator. In TOML: `[egress]` / `allow_hosts = ["host", ".suffix"]`.
    #[serde(default)]
    pub egress: EgressPolicy,

    /// **Credential bindings** the egress gate attaches on the way out (post-360 plan row L). Empty
    /// (default) = none. Each names a host, a form and where its value comes from — never the value,
    /// which is read once at `start()` into the gate (`mycelium::EgressCredentials`) and held only
    /// there. A caller names a binding by its placeholder ([`credential_placeholder`]). In TOML:
    /// `[[egress_credentials]]`; env `GOSSIP_EGRESS_CREDENTIALS` ([`parse_egress_credentials_env`]).
    /// `validate()` refuses a malformed binding by name; `start()` refuses one whose value cannot be
    /// read, and every binding in a build without `gateway` (the gate's HTTP client).
    #[serde(default)]
    pub egress_credentials: Vec<CredentialBinding>,

    /// **Declared MCP bridges** (`[[mcp_bridge]]`): external MCP servers whose tools this node bridges at `start()`
    /// and keeps bridged — re-bridged with backoff when the server cannot be reached, and at once when its tool list
    /// changes; withdrawn at shutdown. Empty (default) = none. Each entry is a [`McpBridgeConfig`]; `validate()` refuses
    /// a malformed one by index, and `start()` refuses the section in a build without `gateway`. Read once, at
    /// `start()`: a change needs a restart. No environment variable.
    #[serde(default)]
    pub mcp_bridge: Vec<McpBridgeConfig>,

    /// `[authority]` — this node's evaluator, execution authority and evidence journal built from its
    /// declaration (identity-and-lifecycle I0). `None` (default): nothing is attached from configuration,
    /// and an embedder attaches in code (`with_action_evaluator`, …) as before. When set, `start()` loads
    /// the unit named by `unit` from `declarations`, builds the reference evaluator from **that unit's**
    /// `[[rule]]`s only, opens the journal, and attaches the evaluator, an execution authority, provider
    /// enforcement and the journal before the lifecycle boundary. A build without `compliance` refuses
    /// the start by name; **an older binary ignores the table silently** (this struct is tolerant, as
    /// every table here is). See [`AuthorityConfig`].
    #[serde(default)]
    pub authority: Option<AuthorityConfig>,

    /// Generic-OIDC SSO config for the gateway (WS4, `compliance` feature).
    /// `None` (default) = no OIDC; gateway auth uses bearer tokens / scoped
    /// tokens only. When set, a presented JWT is validated against the IdP's
    /// JWKS and its groups mapped to gateway scopes. Human-operator auth, not
    /// agent identity.
    #[cfg(feature = "compliance")]
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
    /// An `[oidc]` table in a build without `compliance`: parsed so it cannot vanish, and refused by
    /// `GossipAgent::start()` by name — nothing in this build enforces it. See [`OidcNotInBuild`].
    #[cfg(not(feature = "compliance"))]
    #[serde(default)]
    pub oidc: Option<OidcNotInBuild>,

    /// Mutual TLS configuration.
    ///
    /// `None` (the default) is plaintext gossip with no authentication, for nodes of one machine: a node whose mesh
    /// reaches beyond this host — `bind_address` is not loopback, or a bootstrap peer is not — refuses to start without
    /// `[tls]` unless [`allow_plaintext_mesh`](Self::allow_plaintext_mesh) says so. Set to `Some(TlsConfig::default())`
    /// (or a `TlsConfig` with its fields assigned) to require mTLS: all peers must present a certificate signed by the
    /// cluster CA. From the environment: `GOSSIP_TLS_AUTO_CERT_DIR`, `GOSSIP_TLS_CA_CERT_PEM`, `GOSSIP_TLS_CERT_PEM` and
    /// `GOSSIP_TLS_KEY_PEM`, any one of which turns TLS on and sets that field.
    ///
    /// Requires the `tls` crate feature: a build without it **refuses to start** with this set
    /// (`GossipAgent::start()`), rather than accept the table and run plaintext.
    pub tls: Option<TlsConfig>,

    /// **The explicit insecure opt-in for gossip**: run a mesh that reaches beyond this host without `[tls]`. Default
    /// `false` — such a node refuses to start, naming `tls`. With it, whoever can reach the gossip port is a member and
    /// reads and writes what members do, and whoever is on the path reads and changes it; set it only where the network
    /// itself is the boundary (a private container network, a demonstration). `start()` warns once. Inert with `[tls]`
    /// and on loopback. Set via `GOSSIP_ALLOW_PLAINTEXT_MESH` (`true`/`false`/`1`/`0`/`yes`/`no`; any other value is
    /// refused).
    #[serde(default)]
    pub allow_plaintext_mesh: bool,
}

/// `[authority]` (identity-and-lifecycle I0): where this node's authority comes from — its declaration.
///
/// Unknown keys are refused (`deny_unknown_fields`), so a misspelt field fails the load by name rather
/// than leaving a default in place.
///
/// `#[non_exhaustive]` since 3.0.0, so a setting added later breaks no caller: outside this crate, start from
/// `AuthorityConfig::new(declarations, unit, journal)` and assign what differs (`docs/guide/deprecations.md` §266).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct AuthorityConfig {
    /// The declaration directory: every `*.toml` in it is a unit file (`mycelium wire-check`'s input).
    pub declarations: PathBuf,
    /// The unit that is this node's — matched on its `principal`, the join key of the unit format. Only
    /// its `[[rule]]`s are loaded: a declaration carries no placement, so another unit's rule cannot be
    /// qualified to the node it runs on.
    pub unit: String,
    /// The evidence journal's path (node-local, append-only, fsynced; opened `Strict` at `start()`).
    pub journal: PathBuf,
    /// The execution gate's resource tier: `serialised` (default) or `transactional`. `advisory` is
    /// refused by `validate()` — it is detection only, not admissible in the strict profile.
    #[serde(default)]
    pub tier: AuthorityTier,
    /// The freshness bound *F*, ms: the oldest revocation view present authority may rest on. The
    /// checkpoint interval is *F*/4 and the delivery bound *F*/12. Default 120 000.
    #[serde(default = "default_authority_freshness_ms")]
    pub freshness_ms: u64,
    /// The clock model's skew *s*, ms: how far an issuing authority's clock may stand from this node's. The strict
    /// gate needs *F* > 4*s* and *F*/4 + *F*/12 ≤ *F* − 4*s* — that is, 4*s* ≤ 2*F*/3, so *s* ≤ *F*/6; `start()` refuses
    /// a pair that breaks it, and `validate()` refuses 0. The gate's guarantee assumes issuers really are within it.
    /// Default 1 000. Distinct from `max_clock_drift_ms`, the transport's tolerance for a peer's HLC.
    #[serde(default = "default_authority_skew_ms")]
    pub skew_ms: u64,
    /// The entitlement rule: whose grants this node's execution authority verifies — `node` (default:
    /// grants issued for this node's own principal) or `fleet` (grants from any fleet member, for an
    /// agent on this node granted at another node's gateway).
    #[serde(default)]
    pub entitle_grants: GrantEntitlement,
    /// The scope of the resource the gate guards. Default: the unit's name.
    #[serde(default)]
    pub scope: Option<String>,
}

impl AuthorityConfig {
    /// The three keys an `[authority]` table must name, everything else as such a table naming only those has it.
    pub fn new(declarations: impl Into<PathBuf>, unit: impl Into<String>, journal: impl Into<PathBuf>) -> Self {
        Self {
            declarations: declarations.into(),
            unit: unit.into(),
            journal: journal.into(),
            tier: AuthorityTier::default(),
            freshness_ms: default_authority_freshness_ms(),
            skew_ms: default_authority_skew_ms(),
            entitle_grants: GrantEntitlement::default(),
            scope: None,
        }
    }
}

/// `[authority].tier` — an execution gate's resource tier (`ResourceTier` in `mycelium::mandate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthorityTier {
    /// A single owner orders check and effect.
    #[default]
    Serialised,
    /// A transaction the check sits inside.
    Transactional,
    /// Detection only — refused by `validate()`.
    Advisory,
}

/// `[authority].entitle_grants` — whose grants the execution authority verifies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantEntitlement {
    /// Grants issued for this node's own principal.
    #[default]
    Node,
    /// Grants from any fleet member.
    Fleet,
}

fn default_authority_freshness_ms() -> u64 { 120_000 }
fn default_authority_skew_ms() -> u64 { 1_000 }

fn default_control_max_staleness_ms() -> u64 { 30_000 }

/// The longest window a grant — and a `call:` mandate — is issued for, in seconds (identity-and-lifecycle I4).
/// `mycelium::mandate::grant::GRANT_TTL_CAP_SECS` is this constant.
pub const GRANT_TTL_CAP_SECS: u64 = 3_600;
fn default_call_mandate_ttl_secs() -> u64 { 300 }
fn default_cancel_answer_timeout_ms() -> u64 { 5_000 }
/// The default [`GossipConfig::wal_ack_timeout_ms`]: a node-local journal's acknowledgement bound, and with
/// [`DEFAULT_GOSSIP_ROOM_TIMEOUT_MS`] well inside the SDKs' 30 s request timeout.
pub const DEFAULT_WAL_ACK_TIMEOUT_MS: u64 = 5_000;
/// The default [`GossipConfig::gossip_room_timeout_ms`]: a running shard empties its queue in milliseconds.
pub const DEFAULT_GOSSIP_ROOM_TIMEOUT_MS: u64 = 2_000;
/// The most [`GossipConfig::wal_ack_timeout_ms`] and [`GossipConfig::gossip_room_timeout_ms`] may be: five minutes, past
/// which a bound is no bound to any caller.
pub const LOCAL_WAIT_TIMEOUT_CAP_MS: u64 = 300_000;
fn default_wal_ack_timeout_ms() -> u64 { DEFAULT_WAL_ACK_TIMEOUT_MS }
/// The default [`GossipConfig::evidence_ack_timeout_ms`], and every other node-local journal's bound.
pub const DEFAULT_EVIDENCE_ACK_TIMEOUT_MS: u64 = 5_000;
fn default_evidence_ack_timeout_ms() -> u64 { DEFAULT_EVIDENCE_ACK_TIMEOUT_MS }
/// The default [`GossipConfig::evidence_refusals_per_minute`].
pub const DEFAULT_EVIDENCE_REFUSALS_PER_MINUTE: u32 = 600;
fn default_evidence_refusals_per_minute() -> u32 { DEFAULT_EVIDENCE_REFUSALS_PER_MINUTE }
fn default_gossip_room_timeout_ms() -> u64 { DEFAULT_GOSSIP_ROOM_TIMEOUT_MS }
/// The most `cancel_answer_timeout_ms` may be: the default call window, 300 s — a cancel's answer bounded past the call
/// it cancels bounds nothing.
pub const CANCEL_ANSWER_TIMEOUT_CAP_MS: u64 = 300_000;
fn default_max_drain_secs() -> u64 { 300 }
fn default_grant_retention_secs() -> u64 { 7 * 24 * 3_600 }
fn default_control_min_peers_heard() -> usize { 1 }
fn default_require_identity_proofs() -> bool { true }

/// `GOSSIP_GATEWAY_NAMED_TOKENS` — the named-token table from the environment, so the credential
/// model the docs say to prefer is settable where `gateway_auth_token` is (env-driven deployments:
/// `deploy/kubernetes`, `docker/`; doc-coverage run 17). Format: entries separated by `;`, fields
/// by `|`, scopes by `,` — `ci-bot|s3cr3t|mcp:invoke;skill-server|t0k3n|mesh:serve`. `|` and `;`
/// cannot appear in a name, token or scope. A malformed entry refuses the whole variable.
pub fn parse_named_tokens_env(v: &str) -> Result<Vec<GatewayNamedToken>, GossipError> {
    let mut out = Vec::new();
    for entry in v.split(';').map(str::trim).filter(|e| !e.is_empty()) {
        let mut parts = entry.splitn(3, '|');
        let (name, token, scopes) = match (parts.next(), parts.next(), parts.next()) {
            (Some(n), Some(t), Some(s)) if !n.trim().is_empty() && !t.trim().is_empty() => {
                (n.trim(), t.trim(), s)
            }
            _ => {
                return Err(GossipError::InvalidField {
                    field: "gateway_named_tokens",
                    reason: format!(
                        "GOSSIP_GATEWAY_NAMED_TOKENS entry {entry:?} is not `name|token|scope,scope`"
                    ),
                })
            }
        };
        let scopes: Vec<String> =
            scopes.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        if scopes.is_empty() {
            return Err(GossipError::InvalidField {
                field: "gateway_named_tokens",
                reason: format!("GOSSIP_GATEWAY_NAMED_TOKENS entry {name:?} names no scope"),
            });
        }
        out.push(GatewayNamedToken { name: name.to_string(), token: token.to_string(), scopes });
    }
    Ok(out)
}

/// The entries of a list in an environment variable, separated by commas.
fn listed(v: &str) -> Vec<String> {
    v.split(',').map(str::trim).filter(|e| !e.is_empty()).map(String::from).collect()
}

/// Why the list of authorities `field` cannot be used: an entry that names none, one listed twice, or no `[tls]`.
fn check_authorities(field: &'static str, list: &[String], tls: bool) -> Result<(), GossipError> {
    let refuse = |reason: String| Err(GossipError::InvalidField { field, reason });
    if list.is_empty() {
        return Ok(());
    }
    if !tls || cfg!(not(feature = "tls")) {
        return refuse("a record of an authority is checked for this node's fleet, which only `[tls]` gives it (in a build with the `tls` feature)".into());
    }
    for (i, entry) in list.iter().enumerate() {
        #[cfg(feature = "tls")]
        if let Err(why) = crate::tls::standing::parse_authority(entry) {
            return refuse(why);
        }
        if list[..i].contains(entry) {
            return refuse(format!("`{entry}` is listed twice"));
        }
    }
    Ok(())
}

/// One `gateway_cors_origins` entry: an exact browser origin as the `Origin` header carries it —
/// `http://` or `https://`, a host, an optional port, nothing after. Compared byte for byte, so only the
/// form a browser serialises is accepted: lowercase ASCII host (a browser sends an internationalised name
/// in its `xn--` form), a canonical IP literal (dotted quad without leading zeros; IPv6 bracketed and
/// compressed as a browser writes it), a port of digits with no sign or leading zero and never the
/// scheme's default, no trailing slash. `*` and `null` are refused — a wildcard answers every page, and
/// `null` is the origin of every sandboxed frame and `file:` page; a comma is refused because one entry is
/// one origin (`GOSSIP_GATEWAY_CORS_ORIGINS` splits on it). An entry that passes could be sent by a
/// browser; one that fails never would be, so it is refused rather than silently never matching.
pub fn check_cors_origin(origin: &str) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("{origin:?} is not an exact origin: {why}"));
    if origin == "*" {
        return refuse("a wildcard would let every page read the gateway; list each origin");
    }
    if origin.eq_ignore_ascii_case("null") {
        return refuse("`null` is the origin of every sandboxed frame and file: page");
    }
    if origin.contains(',') {
        return refuse("a comma — one entry is one origin");
    }
    if !origin.is_ascii() {
        return refuse("a browser sends an internationalised host in its ASCII (xn--) form");
    }
    let (scheme, rest) = match origin.split_once("://") {
        Some((sc @ ("http" | "https"), r)) => (sc, r),
        _ => return refuse("it must start with http:// or https:// (lowercase)"),
    };
    if rest.contains(['/', '?', '#', '@', ' ', '*']) || rest.chars().any(|c| c.is_ascii_control()) {
        return refuse("an origin is scheme://host[:port] with no path, query, fragment, credentials or wildcard");
    }
    if rest.chars().any(|c| c.is_ascii_uppercase()) {
        return refuse("browsers send the host in lowercase, so an uppercase entry never matches");
    }
    let (host, port) = if let Some(after) = rest.strip_prefix('[') {
        let Some((inside, tail)) = after.split_once(']') else { return refuse("an unclosed [") };
        match inside.parse::<std::net::Ipv6Addr>() {
            Ok(ip) if whatwg_ipv6(&ip) == inside => {}
            Ok(ip) => return refuse(&format!("a browser writes this IPv6 address as [{}]", whatwg_ipv6(&ip))),
            Err(_) => return refuse("the bracketed host is not an IPv6 address"),
        }
        let port = match tail {
            "" => None,
            t => match t.strip_prefix(':') {
                Some(p) => Some(p),
                None => return refuse("text after the bracketed host"),
            },
        };
        (inside, port)
    } else {
        let (h, p) = match rest.split_once(':') {
            None => (rest, None),
            Some((_, p)) if p.contains(':') => return refuse("an IPv6 host is written in brackets, [::1]"),
            Some((h, p)) => (h, Some(p)),
        };
        if h.is_empty() {
            return refuse("no host");
        }
        if !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_') {
            return refuse("a host is letters, digits, `.`, `-` and `_`");
        }
        // A host of digits and dots is an IPv4 literal to a browser, which writes it canonically.
        if h.chars().all(|c| c.is_ascii_digit() || c == '.') {
            match h.parse::<std::net::Ipv4Addr>() {
                Ok(ip) if ip.to_string() == h => {}
                _ => return refuse("an IPv4 host is a dotted quad without leading zeros, as a browser writes it"),
            }
        }
        (h, p)
    };
    if host.is_empty() {
        return refuse("no host");
    }
    if let Some(p) = port {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) || p.starts_with('0') {
            return refuse("the port is digits with no sign or leading zero");
        }
        match p.parse::<u16>() {
            Ok(0) | Err(_) => return refuse("the port is not 1..=65535"),
            Ok(80) if scheme == "http" => return refuse("a browser leaves out :80 for http, so this entry never matches"),
            Ok(443) if scheme == "https" => return refuse("a browser leaves out :443 for https, so this entry never matches"),
            Ok(_) => {}
        }
    }
    Ok(())
}

/// An IPv6 address as a browser serialises it in an origin (the URL Standard's IPv6 serializer): eight
/// lowercase hex pieces without leading zeros, the first longest run of two or more zero pieces written
/// `::`, and never a dotted IPv4 tail — so `::ffff:127.0.0.1` is `::ffff:7f00:1`, where Rust's `Display`
/// keeps the dots.
fn whatwg_ipv6(ip: &std::net::Ipv6Addr) -> String {
    let seg = ip.segments();
    let (mut best, mut best_len, mut i) = (None, 1usize, 0usize);
    while i < 8 {
        if seg[i] == 0 {
            let start = i;
            while i < 8 && seg[i] == 0 {
                i += 1;
            }
            if i - start > best_len {
                best = Some(start);
                best_len = i - start;
            }
        } else {
            i += 1;
        }
    }
    let hex = |r: &[u16]| r.iter().map(|p| format!("{p:x}")).collect::<Vec<_>>().join(":");
    match best {
        Some(b) => format!("{}::{}", hex(&seg[..b]), hex(&seg[b + best_len..])),
        None => hex(&seg),
    }
}

/// Whether a `gateway_cors_origins` entry (already [`check_cors_origin`]-valid) names a page on this host:
/// `localhost` (or a name under it), an IPv4 address in `127.0.0.0/8`, or `[::1]`. A page on any other
/// origin is served by someone else, so a gateway with no credential model refuses to list it at `start()`.
pub fn cors_origin_is_loopback(origin: &str) -> bool {
    let Some((_, rest)) = origin.split_once("://") else { return false };
    let host = match rest.strip_prefix('[') {
        Some(after) => after.split_once(']').map_or("", |(h, _)| h),
        None => rest.split_once(':').map_or(rest, |(h, _)| h),
    };
    host == "localhost"
        || host.ends_with(".localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.to_canonical().is_loopback())
}

/// The default gossip shard count under `sim`: a constant, where a shipped build reads the host's parallelism. The
/// shard a key maps to is recorded as the channel stream of each send (`gossip/shard{n}`), so a count read from the
/// host made a recording replay only on a machine with as many cores (adopter-surface Y2's replay, 2026-10-28).
#[cfg(feature = "sim")]
pub const SIM_GOSSIP_SHARDS: usize = 4;

impl Default for GossipConfig {
    fn default() -> Self {
        Self {
            bind_address: "127.0.0.1".to_string(),
            advertise_address: None,
            bind_port: 8080,
            cluster_name: None,
            bootstrap_peers: Vec::new(),
            propagation_window_secs: 60,
            health_check_interval_secs: 10,
            membership_cooldown_secs:   None,
            default_ttl: 5,
            max_connections: 1024,
            max_connections_per_source: 0,
            control_lane: true,
            writer_channel_depth: 1024,
            max_forwarding_peers: i64::MAX as usize,
            reconnect_backoff_secs: 5,
            gossip_channel_capacity: 1024,
            gossip_room_timeout_ms: DEFAULT_GOSSIP_ROOM_TIMEOUT_MS,
            wal_ack_timeout_ms: DEFAULT_WAL_ACK_TIMEOUT_MS,
            evidence_ack_timeout_ms: DEFAULT_EVIDENCE_ACK_TIMEOUT_MS,
            evidence_refusals_per_minute: DEFAULT_EVIDENCE_REFUSALS_PER_MINUTE,
            max_seen_entries: 100_000,
            peer_eviction_intervals: 3,
            #[cfg(not(feature = "sim"))]
            gossip_shards: std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .min(16),
            #[cfg(feature = "sim")]
            gossip_shards: SIM_GOSSIP_SHARDS,
            intern_keys: true,
            intern_max_keys: 0,
            ping_peer_sample_size: 20,
            tcp_accept_backlog: 1024,
            max_peers: i64::MAX as usize,
            max_active_connections: 0,
            gossip_fanout: 0,
            swim_failure_detector: true,
            swim_udp_port: None,
            // Membership-gossip rate. Raised from the original 1000 ms / 6 updates: at scale
            // (100 nodes over a lossy bridge) that converged membership to only ~14 known peers
            // — below the de-pin threshold (2k≈24) — so the seed stayed pinned (WS-B M5 Stage-4
            // Docker re-validation). 500 ms / 12 updates ≈ 4× the gossip throughput, lifting
            // N=100 membership over the threshold; one datagram of 13 updates is ~340 B, well
            // under the 512 B MTU budget. Small clusters are unaffected (their sample is tiny).
            swim_probe_interval_ms: 500,
            swim_probe_timeout_ms: 300,
            swim_indirect_probes: 3,
            swim_gossip_updates: 12,
            swim_suspicion_timeout_ms: 4000,
            writer_idle_timeout_secs: 30,
            handshake_timeout_ms: 10_000,
            inbound_idle_timeout_secs: 300,
            peer_read_stall_timeout_ms: 60_000,
            peer_write_stall_timeout_ms: PEER_WRITE_STALL_DEFAULT_MS,
            peer_min_rate_bytes_per_sec: 1024,
            group_aware_forwarding: true,
            epidemic_extra_peers:   3,
            health_check_max_jitter_ms: 0,
            signal_window_secs: 600,
            signal_ordered_delivery:     false,
            signal_reorder_max_hold_ms:  500,
            signal_reorder_max_depth:    64,
            max_store_entries: 0,
            max_clock_drift_ms: crate::hlc::DEFAULT_MAX_CLOCK_DRIFT_MS,
            locality_path:     Vec::new(),
            topology_policies: HashMap::new(),
            http_port:               None,
            http_addr:               "127.0.0.1".to_string(),
            gateway_tls:             None,
            persistence:             None,
            bulk_fetch_timeout_secs:       30,
            max_concurrent_bulk_handlers:  64,
            max_bulk_payload_bytes:        DEFAULT_MAX_BULK_PAYLOAD_BYTES,
            max_inbound_frames_per_sec:    0,
            rate_observation_enabled:      false,
            audit_witness_secs:            21_600,
            rate_aggregate_threshold_fps:  0,
            emergent_detectors_enabled:    false,
            gateway_auth_token:            None,
            gateway_allow_unauthenticated: false,
            gateway_a2a:                   false,
            gateway_a2a_default_skill:     None,
            gateway_cors_origins:          Vec::new(),
            membership_authorities:        Vec::new(),
            capability_authorities:        Vec::new(),
            gateway_max_connections:       1024,
            gateway_scoped_tokens:         Vec::new(),
            gateway_named_tokens:          Vec::new(),
            gateway_consent_principals:    Vec::new(),
            gateway_identity_issuer:       None,
            gateways:                      None,
            require_identity_proofs:       true,
            protected_rpc_kinds:           Vec::new(),
            gateway_mint_call_mandates:    false,
            call_mandate_ttl_secs:         default_call_mandate_ttl_secs(),
            cancel_answer_timeout_ms:      default_cancel_answer_timeout_ms(),
            max_drain_secs:                default_max_drain_secs(),
            grant_retention_secs:          default_grant_retention_secs(),
            collect_expired_records:       false,
            control_max_staleness_ms:      30_000,
            control_min_peers_heard:       1,
            domain_profile:                DomainProfile::Open,
            profile:                       None,
            consensus_require_electorate:  false,
            consensus_record_acceptance_group: false,
            consensus_electorate:          None,
            egress:                        EgressPolicy::default(),
            egress_credentials:            Vec::new(),
            mcp_bridge:                    Vec::new(),
            oidc:                          None,
            authority:                     None,
            tls:                           None,
            allow_plaintext_mesh:          false,
        }
    }
}


/// Why `persistence.base_path` could not be used, read without creating anything: the nearest existing
/// ancestor (the path itself, else its parents) must be a directory that is not read-only. `None` means
/// `start()`'s `create_dir_all` has a fair chance; it still refuses by name if it fails (R7).
fn persistence_base_path_problem(base: &std::path::Path) -> Option<&'static str> {
    let mut cur = Some(base);
    while let Some(p) = cur {
        match fs::metadata(p) {
            Ok(m) if !m.is_dir() => return Some("the nearest existing path is not a directory"),
            Ok(m) if m.permissions().readonly() => return Some("the nearest existing directory is read-only"),
            Ok(_) => return None,
            Err(_) => {
                // A relative path's last parent is `""`, which is the current directory (#665's review, D2).
                let next = p.parent().map(|q| if q.as_os_str().is_empty() { std::path::Path::new(".") } else { q });
                if next == Some(p) {
                    return Some("no ancestor of the path exists");
                }
                cur = next;
            }
        }
    }
    Some("no ancestor of the path exists")
}

impl GossipConfig {
    /// A self-sizing configuration (WS-C M8): [`Default`] with every formula-driven
    /// tuning field set to its `0` "auto" sentinel, so `GossipAgent::new` derives them
    /// from the cluster-size estimate. Use this to deploy a cluster of any size without
    /// hand-computing tuning values; override any individual field afterwards (an explicit
    /// non-zero value always wins). Fan-out (`gossip_fanout`/`max_active_connections`) is
    /// already auto by default — it is resolved live by [`resolved_fanout`].
    ///
    /// See [`derive_unset`](Self::derive_unset), `docs/operations/tuning.md` §Auto-derivation,
    /// and `docs/plans/v2-wsc-metabolism.md`.
    pub fn auto() -> Self {
        Self {
            default_ttl:             0,
            writer_channel_depth:    0,
            max_seen_entries:        0,
            ping_peer_sample_size:   0,
            propagation_window_secs: 0,
            ..Self::default()
        }
    }

    /// Fills size-derived tuning fields left at their `0` "auto" sentinel with closed-form
    /// values from `n` (an estimate of cluster size N; callers pass a lower bound such as
    /// `bootstrap_peers.len() + 1`). Explicit non-zero values — set in code or via
    /// `GOSSIP_*` env — are left untouched, so operator intent always wins.
    ///
    /// Called by `GossipAgent::new` **before** [`validate`](Self::validate), so a derived
    /// field never trips validate's zero-rejection guards. Idempotent: a second call with
    /// no `0` fields left is a no-op. Fan-out is intentionally *not* handled here — it is
    /// resolved live per known-peer count by [`resolved_fanout`] (the single k-resolution
    /// point), which already treats `gossip_fanout = 0` as auto.
    ///
    /// Formulas (see `docs/operations/tuning.md` §Auto-derivation):
    /// - `default_ttl            = max(5, ⌈log₂(N+1)⌉)`  — covers the gossip diameter (invariant 4)
    /// - `writer_channel_depth   = max(1024, N×4)`       — per-peer burst fan-in floor (invariant 5)
    /// - `max_seen_entries       = max(100_000, N×1000)` — dedup horizon scales with origin count
    /// - `ping_peer_sample_size  = min(N, max(20, ⌊√N⌋))` — bounds Ping fan-in at large N
    /// - `propagation_window_secs= max(60, health×eviction×2)` — ≥ eviction window (invariant 3)
    pub fn derive_unset(&mut self, n: usize) {
        let n = n.max(1);
        // ⌈log₂(m)⌉: smallest k with 2^k ≥ m. 0 for m ≤ 1.
        let ceil_log2 = |m: usize| -> usize {
            if m <= 1 { 0 } else { (usize::BITS - (m - 1).leading_zeros()) as usize }
        };
        if self.default_ttl == 0 {
            self.default_ttl = (ceil_log2(n + 1).max(5)).min(u8::MAX as usize) as u8;
        }
        if self.writer_channel_depth == 0 {
            self.writer_channel_depth = Self::auto_writer_channel_depth(n);
        }
        if self.max_seen_entries == 0 {
            self.max_seen_entries = (n.saturating_mul(1_000)).max(100_000);
        }
        if self.ping_peer_sample_size == 0 {
            self.ping_peer_sample_size = integer_sqrt(n).max(20).min(n);
        }
        if self.propagation_window_secs == 0 {
            self.propagation_window_secs = self
                .health_check_interval_secs
                .saturating_mul(self.peer_eviction_intervals)
                .saturating_mul(2)
                .max(60);
        }
    }

    /// The M8 size-derived `writer_channel_depth` for cluster size `n` (`max(1024, N×4)`).
    /// Exposed so the WS-C M9 `ClusterTuner` recommends the *same* value `derive_unset`
    /// would, with no formula drift between startup derivation and live retuning.
    #[inline]
    pub fn auto_writer_channel_depth(n: usize) -> usize {
        n.max(1).saturating_mul(4).max(1024)
    }

    /// Logs a `warn!` for each soft tuning invariant the **resolved** config violates
    /// (`docs/operations/tuning.md` §Hard invariants). Detection, not prevention: the
    /// values are honoured (an operator may know better), exactly like the consensus /
    /// `sys/` tripwires. `validate()` still hard-rejects the structurally-invalid cases
    /// (zero fields, out-of-range bounds); this covers the cross-field relationships
    /// validate does not. Called by `GossipAgent::new` after [`derive_unset`](Self::derive_unset).
    pub fn audit_invariants(&self) {
        // Invariant 1 — backoff must be shorter than the health-check interval (−2 s margin).
        if self.reconnect_backoff_secs + 2 >= self.health_check_interval_secs {
            tracing::warn!(
                reconnect_backoff_secs = self.reconnect_backoff_secs,
                health_check_interval_secs = self.health_check_interval_secs,
                "tuning invariant 1: reconnect_backoff_secs should be < health_check_interval_secs − 2 \
                 (a peer can otherwise be evicted mid-backoff and never reconnect)"
            );
        }
        // Invariant 3 — propagation window must cover the eviction window.
        let eviction_window = self.health_check_interval_secs.saturating_mul(self.peer_eviction_intervals);
        if self.propagation_window_secs < eviction_window {
            tracing::warn!(
                propagation_window_secs = self.propagation_window_secs,
                eviction_window,
                "tuning invariant 3: propagation_window_secs should be ≥ the eviction window \
                 (health_check_interval_secs × peer_eviction_intervals), else a peer can evaporate \
                 from the seen-set before a slow partition heals"
            );
        }
    }

    /// Validates all numeric constraints.
    ///
    /// Called automatically by `GossipAgent::start` and [`load_from_file`](Self::load_from_file).
    /// Call manually after mutating fields directly to catch errors early.
    ///
    /// **Not checked here, across nodes:** `max_connections_per_source` must allow **2 per node** behind
    /// one source address while those nodes run with `control_lane = true` (the default; a gateway minting `call:`
    /// mandates opens its lane to a provider at a cancellable call's dispatch, #952) — the cap is
    /// read on the receiver, the switch on the sender, so no single node's configuration can refuse the
    /// pair. A cap of 1 (or N for N nodes behind one NAT) refuses their lanes: their control frames go by
    /// the shared path only, counted in `control_lane_connect_failed`.
    pub fn validate(&self) -> Result<(), GossipError> {
        if (1..600).contains(&self.audit_witness_secs) {
            return Err(GossipError::InvalidField { field: "audit_witness_secs", reason: "0, for no notes, or at least 600: a node looks at the audit streams every ten minutes".into() });
        }
        // Identity-and-lifecycle I5: a node that verifies exchanged tokens names the client it accepts, and bounds their
        // lifetime within the ceiling.
        #[cfg(feature = "compliance")]
        if let Some(oidc) = &self.oidc {
            if oidc.exchange_audience.as_deref().is_some_and(|a| a.trim().is_empty()) {
                return Err(GossipError::InvalidField { field: "oidc.exchange_audience", reason: "set, it may not be empty".into() });
            }
            // #759's review, L1: the token is bound to the key that signed the envelope; a node with no identity has
            // none to bind it to, and would refuse every exchanged token `ot_unverifiable`.
            if oidc.exchange_audience.is_some() && self.tls.is_none() {
                return Err(GossipError::InvalidField {
                    field: "oidc.exchange_audience",
                    reason: "oidc_exchange_needs_tls: an exchanged token is bound to the node key that signed its envelope, \
                             and a node without [tls] has none, so it would refuse every one — add [tls] or remove \
                             exchange_audience"
                        .into(),
                });
            }
            // #759's review, Q3: the exchanged audience must not be the gateway's, or a user's own gateway-audience token,
            // forwarded unexchanged, would pass the audience check.
            if oidc.exchange_audience.as_deref().is_some_and(|a| a == oidc.audience) {
                return Err(GossipError::InvalidField {
                    field: "oidc.exchange_audience",
                    reason: "oidc_exchange_audience_is_gateway_audience: exchange_audience must differ from audience, or a \
                             user's gateway-audience token, forwarded unexchanged, would be read as an exchanged one"
                        .into(),
                });
            }
            if oidc.exchange_audience.is_some() && oidc.exchange_client_id.as_deref().is_none_or(|c| c.trim().is_empty()) {
                return Err(GossipError::InvalidField {
                    field: "oidc.exchange_client_id",
                    reason: "oidc_exchange_client_unset: with exchange_audience set, the client the gateway exchanges as — \
                             the azp a provider accepts — must be named"
                        .into(),
                });
            }
            if let Some(l) = oidc.exchange_max_lifetime_secs
                && (l == 0 || l > EXCHANGE_MAX_LIFETIME_CEILING_SECS)
            {
                return Err(GossipError::InvalidField {
                    field: "oidc.exchange_max_lifetime_secs",
                    reason: format!("{l}: must be in 1..={EXCHANGE_MAX_LIFETIME_CEILING_SECS}"),
                });
            }
            // I5, the maintainer's decision of 2026-11-11 (#760's review, M1): a node **exchanges** iff
            // `exchange_token_endpoint` is set, and **verifies** iff `exchange_audience` is. An exchanging node names the
            // audience it asks for and the client it asks as (the client check above), and reaches the IdP over https
            // unless the host is loopback (#760's review, L2): the request carries the client secret and the user's token.
            if let Some(endpoint) = oidc.exchange_token_endpoint.as_deref() {
                if endpoint.trim().is_empty() {
                    return Err(GossipError::InvalidField { field: "oidc.exchange_token_endpoint", reason: "set, it may not be empty".into() });
                }
                if oidc.exchange_audience.is_none() {
                    return Err(GossipError::InvalidField {
                        field: "oidc.exchange_audience",
                        reason: "oidc_exchange_audience_unset: with exchange_token_endpoint set, the audience the gateway \
                                 asks the IdP for must be named"
                            .into(),
                    });
                }
                if !exchange_endpoint_is_secure(endpoint) {
                    return Err(GossipError::InvalidField {
                        field: "oidc.exchange_token_endpoint",
                        reason: format!(
                            "oidc_exchange_endpoint_insecure: `{endpoint}` is not https, and its host is not loopback; the \
                             exchange carries the gateway's client secret and the user's token"
                        ),
                    });
                }
            }
        }
        if self.max_bulk_payload_bytes == 0 || self.max_bulk_payload_bytes > MAX_BULK_PAYLOAD_BYTES_CEILING {
            return Err(GossipError::InvalidField {
                field: "max_bulk_payload_bytes",
                reason: format!(
                    "{}: must be in 1..={MAX_BULK_PAYLOAD_BYTES_CEILING} (16 GiB): 0 would refuse every bulk call, and a \
                     responder holds up to this much in memory per in-flight fetch",
                    self.max_bulk_payload_bytes
                ),
            });
        }
        if self.control_max_staleness_ms == 0 {
            return Err(GossipError::InvalidField {
                field: "control_max_staleness_ms",
                reason: "must be > 0: a zero staleness bound holds every governor action forever".into(),
            });
        }
        if self.control_min_peers_heard == 0 {
            return Err(GossipError::InvalidField {
                field: "control_min_peers_heard",
                reason: "must be ≥ 1: a view that heard nobody is not a view".into(),
            });
        }
        // `[authority]` (identity-and-lifecycle I0): what can be judged from the table alone. The rest — the
        // directory, the unit, its rules, the operation map, the gate's parameters — is judged at `start()`,
        // which reads the declaration (`GossipAgent::preflight`).
        if let Some(auth) = &self.authority {
            if auth.unit.trim().is_empty() {
                return Err(GossipError::InvalidField { field: "authority", reason: "`unit` is empty: name the unit (its `principal`) that is this node's".into() });
            }
            if auth.tier == AuthorityTier::Advisory {
                return Err(GossipError::InvalidField {
                    field: "authority",
                    reason: "tier = \"advisory\" is detection only and is not admissible in the strict profile the gate runs; use \"serialised\" or \"transactional\"".into(),
                });
            }
            if auth.freshness_ms == 0 {
                return Err(GossipError::InvalidField { field: "authority", reason: "freshness_ms must be > 0: a zero bound fails every check closed".into() });
            }
            if auth.skew_ms == 0 {
                return Err(GossipError::InvalidField {
                    field: "authority",
                    reason: "skew_ms must be > 0: no two clocks agree exactly, and a zero bound would claim the gate's window holds when it does not".into(),
                });
            }
        }
        // After a leap of the clock, tables of calls and tokens make room by the rule that nothing in them lasts as long as the leap is wide
        // (`Moment::may_forget`). A call's records last an hour, twice the skew and the drain; a token an hour and twice the drift.
        let hour_ms = crate::decision_clock::FOLLOWS_DOWN_MS / 2;
        let skew_ms = self.authority.as_ref().map_or(1_000, |a| a.skew_ms);
        if self.max_drain_secs.saturating_mul(1_000).saturating_add(skew_ms.saturating_mul(2)) > hour_ms {
            return Err(GossipError::InvalidField {
                field: "max_drain_secs",
                reason: format!("{} s: with twice `[authority].skew_ms` it may be 3600 s at most, so at most {} here; a node forgets calls after a jump of its clock by that bound", self.max_drain_secs, hour_ms.saturating_sub(skew_ms.saturating_mul(2)) / 1_000),
            });
        }
        if self.max_clock_drift_ms > hour_ms / 2 {
            return Err(GossipError::InvalidField {
                field: "max_clock_drift_ms",
                reason: format!("{} ms: at most {}, half an hour; a node forgets exchanged tokens after a jump of its clock by that bound. Keep the clocks in step instead", self.max_clock_drift_ms, hour_ms / 2),
            });
        }
        if let Some(g) = &self.consensus_electorate
            && (g.is_empty() || g.contains('/')) {
            return Err(GossipError::InvalidField {
                field: "consensus_electorate",
                reason: format!("{g:?}: a group name, non-empty and without '/'"),
            });
        }
        // Scopes match exactly, or the single wildcard "*". A *family* wildcard such as `llm:*`
        // matches nothing at the gateway (`scope_admits`), so a token written that way admits
        // nothing and nobody is told — refused here, at startup, by name (doc-coverage run 17).
        let malformed = |field: &'static str, scopes: &[String]| -> Result<(), GossipError> {
            for s in scopes {
                if s.contains('*') && s != "*" {
                    return Err(GossipError::InvalidField {
                        field,
                        reason: format!(
                            "scope {s:?}: scopes match exactly or the single wildcard \"*\"; a family \
                             wildcard admits nothing — list `llm:read`, `llm:write`, `llm:invoke` by name"
                        ),
                    });
                }
            }
            Ok(())
        };
        for t in &self.gateway_scoped_tokens { malformed("gateway_scoped_tokens", &t.scopes)?; }
        for t in &self.gateway_named_tokens  { malformed("gateway_named_tokens",  &t.scopes)?; }
        if self.gateways.is_some() && self.tls.is_none() {
            return Err(GossipError::InvalidField {
                field: "gateways",
                reason: "it names the nodes that may speak for a client, and without [tls] any sender can write any node's id: \
                         set [tls], or leave gateways out".into(),
            });
        }
        // Consent has its own authority and one scope (identity-and-lifecycle I7, A): a consent key decides grants
        // and nothing else, so any other scope — `*` included — is refused by name, as is a blank or repeated name.
        for (i, p) in self.gateway_consent_principals.iter().enumerate() {
            // A name no consent certificate can carry would be accepted and never honoured (#810's review): one
            // segment of 1–128 ASCII letters, digits, `-`, `_`, `.`, and not a reserved client name.
            if !crate::tls::valid_client_segment(&p.name) || crate::tls::RESERVED_CLIENT_NAMES.contains(&p.name.as_str()) {
                return Err(GossipError::InvalidField {
                    field: "gateway_consent_principals",
                    reason: format!(
                        "the name {:?} is one no consent certificate can carry: a name is 1-128 ASCII letters, digits, `-`, `_` or `.` \
                         (not `.` or `..`, and not a reserved name such as `legacy`) — write it as `tls issue --client <name> --consent` took it",
                        p.name
                    ),
                });
            }
            if self.gateway_consent_principals[..i].iter().any(|q| q.name == p.name) {
                return Err(GossipError::InvalidField {
                    field: "gateway_consent_principals",
                    reason: format!("the consent principal {:?} is listed twice; one entry holds its authority, so removing it revokes it", p.name),
                });
            }
            // The grade is required and is a consent grade (the maintainer, 2026-11-17: the grade is bound here,
            // outside the KV). Without it the entry would rest on whichever certificate reached the node first.
            if crate::tls::ConsentGrade::parse(&p.signed_with).is_none() {
                let all: Vec<&str> = crate::tls::ConsentGrade::ALL.iter().map(|g| g.as_str()).collect();
                return Err(GossipError::InvalidField {
                    field: "gateway_consent_principals",
                    reason: if p.signed_with.is_empty() {
                        format!("the consent principal {:?} names no grade: set `signed_with` to the one consent grade this gateway accepts for it, one of {all:?}", p.name)
                    } else {
                        format!("signed_with = {:?} for the consent principal {:?} is not a consent grade: one of {all:?}", p.signed_with, p.name)
                    },
                });
            }
            if let Some(other) = p.scopes.iter().find(|s| s.as_str() != CONSENT_PRINCIPAL_SCOPE) {
                return Err(GossipError::InvalidField {
                    field: "gateway_consent_principals",
                    reason: format!(
                        "scope {other:?} for the consent principal {:?}: a consent principal holds `{CONSENT_PRINCIPAL_SCOPE}` or nothing — \
                         it decides grants and presents no bearer; give any other scope to a named token",
                        p.name
                    ),
                });
            }
        }
        // One rule for blank secrets (#598's adversarial review): an empty or whitespace-only token is
        // a secret anyone can present, so it is refused in every form, by name — never counted as a
        // credential at start nor matched at request time.
        let blank = |field: &'static str, token: &str| -> Result<(), GossipError> {
            if token.trim().is_empty() {
                return Err(GossipError::InvalidField {
                    field,
                    reason: "a blank (empty or whitespace-only) token is a secret anyone can present; set a \
                             real secret or remove the entry"
                        .into(),
                });
            }
            Ok(())
        };
        if let Some(t) = &self.gateway_auth_token { blank("gateway_auth_token", t)?; }
        // Credential bindings (post-360 plan row L): each well-formed, names unique, every bound host
        // permitted by the allow-list. The values are not read here — `start()` reads them.
        validate_credential_bindings(&self.egress_credentials, &self.egress)?;
        // Declared MCP bridges: each URL http(s), credential-free and permitted by the allow-list; each named credential a
        // binding that would attach to it.
        validate_mcp_bridges(&self.mcp_bridge, &self.egress, &self.egress_credentials)?;
        for t in &self.gateway_scoped_tokens { blank("gateway_scoped_tokens", &t.token)?; }
        for t in &self.gateway_named_tokens  { blank("gateway_named_tokens",  &t.token)?; }
        #[cfg(feature = "compliance")]
        if let Some(oidc) = &self.oidc {
            for scopes in oidc.group_scopes.values() { malformed("oidc.group_scopes", scopes)?; }
        }
        // The enforced domain profile (item 2 PR 1). Checked first and refused outright: a node
        // that claims the profile and does not meet it should not reach the point of opening a
        // socket, because by then a partner has something to talk to.
        if let Some(p) = &self.profile
            && !PROFILE_NAMES.contains(&p.as_str())
        {
            return Err(GossipError::InvalidField {
                field: "profile",
                reason: format!("unknown guarantee profile '{p}' (known: {})", PROFILE_NAMES.join(", ")),
            });
        }
        if self.domain_profile == DomainProfile::Enforced {
            if self.swim_failure_detector {
                return Err(GossipError::InvalidField {
                    field: "swim_failure_detector",
                    reason: "the enforced domain profile requires SWIM off: its control datagrams \
                             are unauthenticated UDP (swim.rs signs nothing), and a membership \
                             protocol any host on the path can forge is not one to run at a \
                             federation boundary (docs/design/federated-domains.md §9)".into(),
                });
            }
            if self.tls.is_none() {
                return Err(GossipError::InvalidField {
                    field: "tls",
                    reason: "the enforced domain profile requires TLS: admission IS the domain, and \
                             without a per-node CA root 'independently admitted' has no mechanism \
                             behind it (docs/design/federated-domains.md §1, §9)".into(),
                });
            }
        }
        if self.bind_address.is_empty() {
            return Err(GossipError::InvalidField { field: "bind_address", reason: "cannot be empty".into() });
        }
        self.bind_address.parse::<std::net::IpAddr>().map_err(|_| {
            GossipError::InvalidField {
                field: "bind_address",
                reason: format!("'{}' is not a valid IP address", self.bind_address),
            }
        })?;
        if self.bind_port == 0 {
            return Err(GossipError::InvalidField { field: "bind_port", reason: "cannot be zero".into() });
        }
        // SWIM timing fields (audit 2026-07-15 pass 4): a zero probe interval PANICS
        // `tokio::time::interval` — a node-abort under the release `panic="abort"` profile — and zero
        // timeouts cause instant false peer eviction. Enforced only when the detector is active (the
        // fields are inert otherwise). The prober also `.max(1ms)`-guards the interval as belt-and-braces.
        if self.swim_failure_detector {
            for (field, val) in [
                ("swim_probe_interval_ms",    self.swim_probe_interval_ms),
                ("swim_probe_timeout_ms",     self.swim_probe_timeout_ms),
                ("swim_suspicion_timeout_ms", self.swim_suspicion_timeout_ms),
            ] {
                if val == 0 {
                    return Err(GossipError::InvalidField {
                        field, reason: "cannot be zero when swim_failure_detector is enabled".into(),
                    });
                }
            }
            // ER37 (R8-07): a sample is half most-recently-changed, half uniform-random
            // (`SwimMembership::gossip_sample`); with one slot the random half is empty, so the roster's long
            // tail never re-disseminates, and with none only the sender's own state travels.
            if self.swim_gossip_updates < 2 {
                return Err(GossipError::InvalidField {
                    field:  "swim_gossip_updates",
                    reason: format!(
                        "is {}; it must be at least 2 when swim_failure_detector is enabled — one slot for the \
                         most recent change and one for a random member, without which the rest of the roster is \
                         never re-gossiped",
                        self.swim_gossip_updates
                    ),
                });
            }
        }
        if self.max_connections == 0 {
            return Err(GossipError::InvalidField { field: "max_connections", reason: "cannot be zero".into() });
        }
        if self.max_connections > 65535 {
            return Err(GossipError::InvalidField {
                field: "max_connections",
                reason: "cannot exceed 65535 (practical file-descriptor budget \
                         per process; each inbound connection consumes one fd)".into(),
            });
        }
        if self.health_check_interval_secs == 0 {
            return Err(GossipError::InvalidField {
                field: "health_check_interval_secs",
                reason: "cannot be zero".into(),
            });
        }
        if self.health_check_interval_secs > 3600 {
            return Err(GossipError::InvalidField {
                field: "health_check_interval_secs",
                reason: "cannot exceed 3600 seconds (1 hour)".into(),
            });
        }
        if self.default_ttl == 0 {
            return Err(GossipError::InvalidField { field: "default_ttl", reason: "cannot be zero".into() });
        }
        if self.propagation_window_secs == 0 {
            return Err(GossipError::InvalidField {
                field: "propagation_window_secs",
                reason: "cannot be zero".into(),
            });
        }
        if self.writer_channel_depth == 0 {
            return Err(GossipError::InvalidField {
                field: "writer_channel_depth",
                reason: "cannot be zero".into(),
            });
        }
        if self.writer_channel_depth < 64 {
            tracing::warn!(
                "writer_channel_depth {} is below 64; frame drops are likely in clusters with more than 16 nodes",
                self.writer_channel_depth,
            );
        }
        if self.gossip_channel_capacity == 0 {
            return Err(GossipError::InvalidField {
                field: "gossip_channel_capacity",
                reason: "cannot be zero".into(),
            });
        }
        for (field, v, max) in [("handshake_timeout_ms", self.handshake_timeout_ms, 600_000),
                                ("peer_read_stall_timeout_ms", self.peer_read_stall_timeout_ms, 3_600_000),
                                ("peer_write_stall_timeout_ms", self.peer_write_stall_timeout_ms, 3_600_000)] {
            if v == 0 || v > max {
                return Err(GossipError::InvalidField {
                    field,
                    reason: format!("must be in 1..={max} ms, got {v}"),
                });
            }
        }
        if self.inbound_idle_timeout_secs != 0
            && self.writer_idle_timeout_secs != 0
            && self.inbound_idle_timeout_secs <= self.writer_idle_timeout_secs
        {
            return Err(GossipError::InvalidField {
                field: "inbound_idle_timeout_secs",
                reason: format!(
                    "must exceed writer_idle_timeout_secs ({}) so a peer's writer closes an idle \
                     link before this node does, got {}",
                    self.writer_idle_timeout_secs, self.inbound_idle_timeout_secs,
                ),
            });
        }
        if self.max_seen_entries == 0 {
            return Err(GossipError::InvalidField {
                field: "max_seen_entries",
                reason: "cannot be zero".into(),
            });
        }
        if self.peer_eviction_intervals == 0 {
            return Err(GossipError::InvalidField {
                field: "peer_eviction_intervals",
                reason: "cannot be zero".into(),
            });
        }
        if self.gossip_shards == 0 {
            return Err(GossipError::InvalidField { field: "gossip_shards", reason: "cannot be zero".into() });
        }
        if self.reconnect_backoff_secs == 0 {
            return Err(GossipError::InvalidField {
                field: "reconnect_backoff_secs",
                reason: "must be at least 1; set to 1 to retry as aggressively as possible".into(),
            });
        }
        if self.reconnect_backoff_secs > 300 {
            return Err(GossipError::InvalidField {
                field: "reconnect_backoff_secs",
                reason: "cannot exceed 300 seconds; frames to unreachable peers are dropped \
                         during backoff, so large values impair convergence — increase \
                         health_check_interval_secs instead".into(),
            });
        }
        if self.ping_peer_sample_size == 0 {
            return Err(GossipError::InvalidField {
                field: "ping_peer_sample_size",
                reason: "cannot be zero".into(),
            });
        }
        if self.tcp_accept_backlog == 0 {
            return Err(GossipError::InvalidField {
                field: "tcp_accept_backlog",
                reason: "cannot be zero".into(),
            });
        }
        if self.max_peers == 0 {
            return Err(GossipError::InvalidField {
                field: "max_peers",
                reason: "cannot be zero".into(),
            });
        }
        if self.max_forwarding_peers > 100 && self.bootstrap_peers.len() > 20 {
            tracing::warn!(
                bootstrap_peers = self.bootstrap_peers.len(),
                max_forwarding_peers = self.max_forwarding_peers,
                "max_forwarding_peers is unlimited with a large bootstrap set; \
                 consider capping it (e.g. 32) to avoid O(N²) gossip traffic",
            );
        }
        if let Some(p) = self.http_port {
            if p == 0 {
                return Err(GossipError::InvalidField { field: "http_port", reason: "cannot be zero".into() });
            }
            if p == self.bind_port {
                return Err(GossipError::FieldConflict {
                    field_a: "http_port",
                    field_b: "bind_port",
                    reason:  "must differ".into(),
                });
            }
            if self.http_addr.is_empty() {
                return Err(GossipError::InvalidField { field: "http_addr", reason: "cannot be empty".into() });
            }
            self.http_addr.parse::<std::net::IpAddr>().map_err(|_| {
                GossipError::InvalidField {
                    field:  "http_addr",
                    reason: format!("'{}' is not a valid IP address", self.http_addr),
                }
            })?;
        }
        // Identity-and-lifecycle I4: the `call:` mandate's settings.
        if self.call_mandate_ttl_secs == 0 || self.call_mandate_ttl_secs > GRANT_TTL_CAP_SECS {
            return Err(GossipError::InvalidField {
                field:  "call_mandate_ttl_secs",
                reason: format!("must be in 1..={GRANT_TTL_CAP_SECS} (GRANT_TTL_CAP_SECS: a provider holds a call: window no longer), got {}", self.call_mandate_ttl_secs),
            });
        }
        for (field, ms) in [("gossip_room_timeout_ms", self.gossip_room_timeout_ms), ("wal_ack_timeout_ms", self.wal_ack_timeout_ms), ("evidence_ack_timeout_ms", self.evidence_ack_timeout_ms)] {
            if ms == 0 || ms > LOCAL_WAIT_TIMEOUT_CAP_MS {
                return Err(GossipError::InvalidField {
                    field,
                    reason: format!("must be in 1..={LOCAL_WAIT_TIMEOUT_CAP_MS}, got {ms}: a local write's wait is always bounded"),
                });
            }
        }
        if self.cancel_answer_timeout_ms == 0 || self.cancel_answer_timeout_ms > CANCEL_ANSWER_TIMEOUT_CAP_MS {
            return Err(GossipError::InvalidField {
                field:  "cancel_answer_timeout_ms",
                reason: format!("must be in 1..={CANCEL_ANSWER_TIMEOUT_CAP_MS} (the default call window), got {}", self.cancel_answer_timeout_ms),
            });
        }
        if self.grant_retention_secs < GRANT_TTL_CAP_SECS {
            return Err(GossipError::InvalidField {
                field:  "grant_retention_secs",
                reason: format!("must be at least {GRANT_TTL_CAP_SECS} (GRANT_TTL_CAP_SECS, the longest grant window): a grant's records are never collected while it can be presented; got {}", self.grant_retention_secs),
            });
        }
        if self.gateway_max_connections == 0 || self.gateway_max_connections > 65535 {
            return Err(GossipError::InvalidField {
                field:  "gateway_max_connections",
                reason: format!("must be in 1..=65535 (each connection consumes one fd), got {}",
                                self.gateway_max_connections),
            });
        }
        if self.gateway_a2a && self.http_port.is_none() {
            return Err(GossipError::InvalidField {
                field:  "gateway_a2a",
                reason: "set without http_port: there is no gateway to serve /a2a and its card on".into(),
            });
        }
        check_authorities("membership_authorities", &self.membership_authorities, self.tls.is_some())?;
        check_authorities("capability_authorities", &self.capability_authorities, self.tls.is_some())?;
        if !self.gateway_cors_origins.is_empty() && self.http_port.is_none() {
            return Err(GossipError::InvalidField {
                field:  "gateway_cors_origins",
                reason: "set without http_port: there is no gateway to answer cross-origin reads".into(),
            });
        }
        for origin in &self.gateway_cors_origins {
            if let Err(reason) = check_cors_origin(origin) {
                return Err(GossipError::InvalidField { field: "gateway_cors_origins", reason });
            }
        }
        for seg in &self.locality_path {
            if seg.is_empty() {
                return Err(GossipError::InvalidField {
                    field:  "locality_path",
                    reason: "segments must be non-empty".into(),
                });
            }
        }
        for (group, policy) in &self.topology_policies {
            if policy.enforcement == TopologyEnforcement::Hard {
                if policy.spread_depth.is_none() {
                    return Err(GossipError::InvalidField {
                        field:  "topology_policies",
                        reason: format!("[{group}] requires spread_depth when enforcement = Hard"),
                    });
                }
                if policy.spread_min_distinct < 2 {
                    return Err(GossipError::InvalidField {
                        field:  "topology_policies",
                        reason: format!("[{group}] requires spread_min_distinct >= 2 when enforcement = Hard"),
                    });
                }
            }
        }
        if let Some(p) = &self.persistence {
            if p.snapshot_wal_threshold == 0 {
                return Err(GossipError::InvalidField {
                    field:  "persistence.snapshot_wal_threshold",
                    reason: "cannot be zero".into(),
                });
            }
            if p.snapshot_interval_secs == 0 {
                return Err(GossipError::InvalidField {
                    field:  "persistence.snapshot_interval_secs",
                    reason: "cannot be zero".into(),
                });
            }
            // An early warning that creates nothing. This used to probe by `create_dir_all`, so a
            // validator wrote to disk: `load_from_file` created the data directory before the node id
            // was known, and `mycelium doctor` — which must touch no disk (adopter-surface X1) — would
            // have too. It now reads only: the nearest existing ancestor of `base_path` must be a
            // writable directory. `start()` creates the node's own directory and refuses by name if
            // it cannot (R7); that refusal is unchanged.
            if !p.base_path.as_os_str().is_empty()
                && let Some(problem) = persistence_base_path_problem(&p.base_path)
            {
                tracing::warn!(
                    path = %p.base_path.display(),
                    problem,
                    "persistence.base_path: start() will refuse unless this changes",
                );
            }
        }
        Ok(())
    }

    /// The membership-governor cooldown in force: the explicit `membership_cooldown_secs`, or the
    /// documented default of [`DEFAULT_MEMBERSHIP_COOLDOWN_TICKS`] × `health_check_interval_secs`;
    /// never below one second.
    pub fn membership_cooldown(&self) -> std::time::Duration {
        let secs = self
            .membership_cooldown_secs
            .unwrap_or_else(|| self.health_check_interval_secs.saturating_mul(DEFAULT_MEMBERSHIP_COOLDOWN_TICKS))
            .max(1);
        std::time::Duration::from_secs(secs)
    }

    /// The prefix of every node-configuration environment variable. A set variable with this prefix that no reader
    /// consumes — in neither [`ENV_OVERRIDES`](Self::ENV_OVERRIDES) nor [`ENV_READ_ELSEWHERE`](Self::ENV_READ_ELSEWHERE)
    /// — is warned about by [`apply_env_overrides`](Self::apply_env_overrides) ([`unknown_env_vars`](Self::unknown_env_vars)).
    pub const ENV_PREFIX: &'static str = "GOSSIP_";

    /// The `GOSSIP_*` variables read somewhere other than [`apply_env_overrides`](Self::apply_env_overrides): the
    /// `mycelium` binary's recording switches (`src/main.rs`, builds with `sim`). Known, so never reported by
    /// [`unknown_env_vars`](Self::unknown_env_vars). `every_gossip_env_var_read_in_the_workspace_is_known` (in the
    /// `mycelium` crate's `doctor` tests) scans the workspace's sources and holds every `"GOSSIP_…"` name they read to
    /// this list or `ENV_OVERRIDES`: a new reader outside `apply_env_overrides` is added here.
    pub const ENV_READ_ELSEWHERE: &'static [&'static str] = &["GOSSIP_RECORD_BUNDLE_DIR", "GOSSIP_RECORD_SEED"];

    /// Settings a release removed, each `(file key, environment variable, what a node does now, the value that names what
    /// every node now does)`. One that is still named refuses the start: the file key at
    /// [`parse_file_text`](Self::parse_file_text), in any table this node reads, and the variable at
    /// [`apply_env_overrides`](Self::apply_env_overrides). The last value, where there is one, starts, and is logged as
    /// having no effect. An unknown key is only warned about (`deprecations.md` §221), because it may be a newer
    /// release's; a removed one is known, and a node that ignored it would run in a way its operator did not ask for. A
    /// program that deserialises `GossipConfig` itself, through neither door, keeps serde's tolerance of a key the struct
    /// does not have.
    #[allow(clippy::type_complexity)]
    pub const REMOVED_SETTINGS: &'static [(&'static str, &'static str, &'static str, Option<&'static str>)] = &[
        (
            "gateway_caller_profile",
            "GOSSIP_GATEWAY_CALLER_PROFILE",
            "A gateway no longer dispatches a client's call as itself; the call carries that client's caller context. \
             Delete the setting, and read docs/guide/deprecations.md section 261 for the allow-lists to change and the \
             ones to keep",
            Some("secure"),
        ),
        (
            "consensus_votes_to_proposer",
            "GOSSIP_CONSENSUS_VOTES_TO_PROPOSER",
            "A node always sends its phase-2 votes as `true`, the default since 2.44.0, did, and there is no opt-out. \
             Delete the setting (docs/guide/deprecations.md section 262)",
            None,
        ),
        (
            "kv_require_signed_frames",
            "GOSSIP_KV_REQUIRE_SIGNED_FRAMES",
            "It did nothing. With [tls] a node refuses every unsigned write that is gossiped to it, and without [tls] none, whatever \
             this said. Take the line out, and set [tls] where such writes must be refused (docs/guide/deprecations.md section 260)",
            None,
        ),
        (
            "gateway_accept_unnamed_decisions",
            "GOSSIP_GATEWAY_ACCEPT_UNNAMED_DECISIONS",
            "A grant decision always names what its decider saw of the request; one that names nothing is refused \
             (decision_names_nothing), and there is no opt-out. Delete the setting, and decide with \
             grant_decide(record, decision)",
            Some("false"),
        ),
    ];

    /// The one check of a removed setting `key`, set to `value` at `source` (its path in the file, or its variable).
    fn check_removed(key: &'static str, source: &str, value: &str) -> Result<(), GossipError> {
        let Some((_, _, why, no_effect)) = Self::REMOVED_SETTINGS.iter().find(|(k, ..)| *k == key) else { return Ok(()) };
        if no_effect.is_some_and(|n| value.trim().eq_ignore_ascii_case(n)) {
            tracing::warn!("`{source}` has no effect and can be deleted: it was removed in 3.0.0, and every node does what this value named");
            return Ok(());
        }
        Err(GossipError::InvalidField { field: key, reason: format!("`{source}` = {value:?} is refused: the setting was removed in 3.0.0. {why}") })
    }

    /// Whether `name` is a `GOSSIP_*` variable some reader consumes ([`ENV_OVERRIDES`](Self::ENV_OVERRIDES) or
    /// [`ENV_READ_ELSEWHERE`](Self::ENV_READ_ELSEWHERE)).
    pub fn is_known_env_var(name: &str) -> bool {
        Self::ENV_OVERRIDES.iter().any(|(v, _)| *v == name) || Self::ENV_READ_ELSEWHERE.contains(&name)
    }

    /// Of `names`, those with the [`ENV_PREFIX`](Self::ENV_PREFIX) that no reader consumes, sorted and deduplicated —
    /// a misspelt variable (`GOSSIP_BIND_PROT`), or one only a newer release reads. A removed setting's variable is not
    /// listed: it is refused, not ignored ([`REMOVED_SETTINGS`](Self::REMOVED_SETTINGS)). Pure: it reads no environment and
    /// logs nothing. A name is compared as it is spelt, except on Windows, whose environment is case-insensitive and
    /// whose `env::var` reads `Gossip_Bind_Port` as `GOSSIP_BIND_PORT`: there it is compared upper-cased.
    pub fn unknown_env_vars_in<I, S>(names: I) -> Vec<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let mut out: Vec<String> = names
            .into_iter()
            .map(|n| n.as_ref().to_string_lossy().into_owned())
            .filter(|n| {
                let n = if cfg!(windows) { n.to_ascii_uppercase() } else { n.clone() };
                n.starts_with(Self::ENV_PREFIX)
                    && !Self::is_known_env_var(&n)
                    && !Self::REMOVED_SETTINGS.iter().any(|(_, var, ..)| *var == n)
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The node's name in the fleet: [`advertise_address`](Self::advertise_address), or else `bind_address`, with `bind_port`. Refused for
    /// an address that is no one machine's (`0.0.0.0`, `::`).
    pub fn node_id(&self) -> Result<NodeId, GossipError> {
        let (field, address) = match &self.advertise_address {
            Some(a) => ("advertise_address", a),
            None => ("bind_address", &self.bind_address),
        };
        let ip: std::net::IpAddr = address.parse().map_err(|_| GossipError::InvalidField { field, reason: format!("'{address}' is not a valid IP address") })?;
        if ip.to_canonical().is_unspecified() {
            return Err(GossipError::InvalidField {
                field: "advertise_address",
                reason: format!(
                    "the node would be known as `{address}:{}`, which is every interface of any machine and no node's name: two such \
                     nodes would be one to the fleet. Set `advertise_address` (GOSSIP_ADVERTISE_ADDRESS) to the address the \
                     others reach this node at, or bind that address",
                    self.bind_port
                ),
            });
        }
        NodeId::new(address, self.bind_port)
    }

    /// The set `GOSSIP_*` environment variables no reader consumes ([`unknown_env_vars_in`](Self::unknown_env_vars_in)
    /// over this process's environment). [`apply_env_overrides`](Self::apply_env_overrides) logs each once at `warn!`
    /// and goes on — a variable is warned about, never refused (`deprecations.md` §221) — and `mycelium doctor` reports
    /// them as `unknown_env_vars`.
    pub fn unknown_env_vars() -> Vec<String> {
        Self::unknown_env_vars_in(env::vars_os().map(|(k, _)| k))
    }

    /// Every environment variable [`apply_env_overrides`](Self::apply_env_overrides) reads, with the field it sets
    /// (the name the JSON form gives it). A variable that is set is applied, whatever its value, so a reader that names
    /// a field's source — `mycelium doctor` — attributes the field to the environment by this table rather than by
    /// comparing values: an override equal to the default or to the file's value is still the environment's
    /// (engineering review ER46). `env_overrides_table_names_every_variable_read` holds it equal to the function.
    pub const ENV_OVERRIDES: &'static [(&'static str, &'static str)] = &[
    ("GOSSIP_BIND_ADDRESS", "bind_address"),
    ("GOSSIP_ADVERTISE_ADDRESS", "advertise_address"),
    ("GOSSIP_BIND_PORT", "bind_port"),
    ("GOSSIP_CLUSTER_NAME", "cluster_name"),
    ("GOSSIP_PROPAGATION_WINDOW_SECS", "propagation_window_secs"),
    ("GOSSIP_HEALTH_CHECK_INTERVAL_SECS", "health_check_interval_secs"),
    ("GOSSIP_DEFAULT_TTL", "default_ttl"),
    ("GOSSIP_MAX_CONNECTIONS", "max_connections"),
    ("GOSSIP_MAX_CONNECTIONS_PER_SOURCE", "max_connections_per_source"),
    ("GOSSIP_WRITER_CHANNEL_DEPTH", "writer_channel_depth"),
    ("GOSSIP_MAX_FORWARDING_PEERS", "max_forwarding_peers"),
    ("GOSSIP_RECONNECT_BACKOFF_SECS", "reconnect_backoff_secs"),
    ("GOSSIP_GOSSIP_CHANNEL_CAPACITY", "gossip_channel_capacity"),
    ("GOSSIP_GOSSIP_ROOM_TIMEOUT_MS", "gossip_room_timeout_ms"),
    ("GOSSIP_WAL_ACK_TIMEOUT_MS", "wal_ack_timeout_ms"),
    ("GOSSIP_EVIDENCE_ACK_TIMEOUT_MS", "evidence_ack_timeout_ms"),
    ("GOSSIP_EVIDENCE_REFUSALS_PER_MINUTE", "evidence_refusals_per_minute"),
    ("GOSSIP_MAX_SEEN_ENTRIES", "max_seen_entries"),
    ("GOSSIP_PEER_EVICTION_INTERVALS", "peer_eviction_intervals"),
    ("GOSSIP_GOSSIP_SHARDS", "gossip_shards"),
    ("GOSSIP_INTERN_KEYS", "intern_keys"),
    ("GOSSIP_INTERN_MAX_KEYS", "intern_max_keys"),
    ("GOSSIP_BOOTSTRAP_PEERS", "bootstrap_peers"),
    ("GOSSIP_PING_PEER_SAMPLE_SIZE", "ping_peer_sample_size"),
    ("GOSSIP_TCP_ACCEPT_BACKLOG", "tcp_accept_backlog"),
    ("GOSSIP_MAX_PEERS", "max_peers"),
    ("GOSSIP_WRITER_IDLE_TIMEOUT_SECS", "writer_idle_timeout_secs"),
    ("GOSSIP_HANDSHAKE_TIMEOUT_MS", "handshake_timeout_ms"),
    ("GOSSIP_INBOUND_IDLE_TIMEOUT_SECS", "inbound_idle_timeout_secs"),
    ("GOSSIP_PEER_READ_STALL_TIMEOUT_MS", "peer_read_stall_timeout_ms"),
    ("GOSSIP_PEER_WRITE_STALL_TIMEOUT_MS", "peer_write_stall_timeout_ms"),
    ("GOSSIP_PEER_MIN_RATE_BYTES_PER_SEC", "peer_min_rate_bytes_per_sec"),
    ("GOSSIP_MAX_ACTIVE_CONNECTIONS", "max_active_connections"),
    ("GOSSIP_FANOUT", "gossip_fanout"),
    ("GOSSIP_CONTROL_LANE", "control_lane"),
    ("GOSSIP_SWIM_FAILURE_DETECTOR", "swim_failure_detector"),
    ("GOSSIP_SWIM_UDP_PORT", "swim_udp_port"),
    ("GOSSIP_SWIM_PROBE_INTERVAL_MS", "swim_probe_interval_ms"),
    ("GOSSIP_SWIM_PROBE_TIMEOUT_MS", "swim_probe_timeout_ms"),
    ("GOSSIP_SWIM_INDIRECT_PROBES", "swim_indirect_probes"),
    ("GOSSIP_SWIM_GOSSIP_UPDATES", "swim_gossip_updates"),
    ("GOSSIP_SWIM_SUSPICION_TIMEOUT_MS", "swim_suspicion_timeout_ms"),
    ("GOSSIP_GROUP_AWARE_FORWARDING", "group_aware_forwarding"),
    ("GOSSIP_HEALTH_CHECK_MAX_JITTER_MS", "health_check_max_jitter_ms"),
    ("GOSSIP_SIGNAL_WINDOW_SECS", "signal_window_secs"),
    ("GOSSIP_MAX_STORE_ENTRIES", "max_store_entries"),
    ("GOSSIP_MAX_CLOCK_DRIFT_MS", "max_clock_drift_ms"),
    ("GOSSIP_EPIDEMIC_EXTRA_PEERS", "epidemic_extra_peers"),
    ("GOSSIP_MAX_CONCURRENT_BULK_HANDLERS", "max_concurrent_bulk_handlers"),
    ("GOSSIP_MAX_BULK_PAYLOAD_BYTES", "max_bulk_payload_bytes"),
    ("GOSSIP_MAX_INBOUND_FRAMES_PER_SEC", "max_inbound_frames_per_sec"),
    ("GOSSIP_RATE_OBSERVATION", "rate_observation_enabled"),
    ("GOSSIP_AUDIT_WITNESS_SECS", "audit_witness_secs"),
    ("GOSSIP_RATE_AGGREGATE_THRESHOLD_FPS", "rate_aggregate_threshold_fps"),
    ("GOSSIP_EMERGENT_DETECTORS", "emergent_detectors_enabled"),
    ("GOSSIP_REQUIRE_IDENTITY_PROOFS", "require_identity_proofs"),
    ("GOSSIP_MEMBERSHIP_COOLDOWN_SECS", "membership_cooldown_secs"),
    ("GOSSIP_GATEWAY_IDENTITY_ISSUER", "gateway_identity_issuer"),
    ("GOSSIP_GATEWAYS", "gateways"),
    ("GOSSIP_CONTROL_MAX_STALENESS_MS", "control_max_staleness_ms"),
    ("GOSSIP_CONTROL_MIN_PEERS_HEARD", "control_min_peers_heard"),
    ("GOSSIP_GATEWAY_NAMED_TOKENS", "gateway_named_tokens"),
    ("GOSSIP_PROTECTED_RPC_KINDS", "protected_rpc_kinds"),
    ("GOSSIP_EGRESS_CREDENTIALS", "egress_credentials"),
    ("GOSSIP_PROFILE", "profile"),
    ("GOSSIP_CONSENSUS_REQUIRE_ELECTORATE", "consensus_require_electorate"),
    ("GOSSIP_CONSENSUS_RECORD_ACCEPTANCE_GROUP", "consensus_record_acceptance_group"),
    ("GOSSIP_CONSENSUS_ELECTORATE", "consensus_electorate"),
    ("GOSSIP_DOMAIN_PROFILE", "domain_profile"),
    ("GOSSIP_LOCALITY_PATH", "locality_path"),
    ("GOSSIP_HTTP_PORT", "http_port"),
    ("GOSSIP_HTTP_ADDR", "http_addr"),
    ("GOSSIP_GATEWAY_AUTH_TOKEN", "gateway_auth_token"),
    ("GOSSIP_GATEWAY_CORS_ORIGINS", "gateway_cors_origins"),
    ("GOSSIP_MEMBERSHIP_AUTHORITIES", "membership_authorities"),
    ("GOSSIP_CAPABILITY_AUTHORITIES", "capability_authorities"),
    ("GOSSIP_GATEWAY_MAX_CONNECTIONS", "gateway_max_connections"),
    ("GOSSIP_GATEWAY_MINT_CALL_MANDATES", "gateway_mint_call_mandates"),
    ("GOSSIP_COLLECT_EXPIRED_RECORDS", "collect_expired_records"),
    ("GOSSIP_CALL_MANDATE_TTL_SECS", "call_mandate_ttl_secs"),
    ("GOSSIP_CANCEL_ANSWER_TIMEOUT_MS", "cancel_answer_timeout_ms"),
    ("GOSSIP_MAX_DRAIN_SECS", "max_drain_secs"),
    ("GOSSIP_GRANT_RETENTION_SECS", "grant_retention_secs"),
    ("GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED", "gateway_allow_unauthenticated"),
    ("GOSSIP_ALLOW_PLAINTEXT_MESH", "allow_plaintext_mesh"),
    ("GOSSIP_TLS_AUTO_CERT_DIR", "tls"),
    ("GOSSIP_TLS_CA_CERT_PEM", "tls"),
    ("GOSSIP_TLS_CERT_PEM", "tls"),
    ("GOSSIP_TLS_KEY_PEM", "tls"),
    ("GOSSIP_GATEWAY_A2A", "gateway_a2a"),
    ("GOSSIP_GATEWAY_A2A_DEFAULT_SKILL", "gateway_a2a_default_skill"),
    ];

    /// Applies `GOSSIP_*` environment variable overrides to this config in-place.
    ///
    /// Called automatically by [`load_from_file`](Self::load_from_file). Call
    /// manually when constructing a `GossipConfig` programmatically and env var
    /// overrides should take effect — e.g. container deployments that configure
    /// entirely through environment variables and have no config file.
    ///
    /// **Note:** this method does _not_ call [`validate`](Self::validate). Callers
    /// must invoke `validate()` separately after all overrides are applied.
    ///
    /// Fields that can be overridden include (the full list, with each variable's field, is
    /// `docs/reference/configuration.md`): `GOSSIP_BIND_ADDRESS`, `GOSSIP_BIND_PORT`,
    /// `GOSSIP_PROPAGATION_WINDOW_SECS`, `GOSSIP_HEALTH_CHECK_INTERVAL_SECS`,
    /// `GOSSIP_DEFAULT_TTL`, `GOSSIP_MAX_CONNECTIONS`, `GOSSIP_GATEWAY_MAX_CONNECTIONS`, `GOSSIP_WRITER_CHANNEL_DEPTH`,
    /// `GOSSIP_MAX_FORWARDING_PEERS`, `GOSSIP_RECONNECT_BACKOFF_SECS`,
    /// `GOSSIP_GOSSIP_CHANNEL_CAPACITY`, `GOSSIP_MAX_SEEN_ENTRIES`,
    /// `GOSSIP_PEER_EVICTION_INTERVALS`, `GOSSIP_GOSSIP_SHARDS`,
    /// `GOSSIP_INTERN_KEYS` (`true`/`false`/`1`/`0`), `GOSSIP_INTERN_MAX_KEYS`,
    /// `GOSSIP_BOOTSTRAP_PEERS` (comma-separated
    /// `ip:port` list), `GOSSIP_PING_PEER_SAMPLE_SIZE`, `GOSSIP_TCP_ACCEPT_BACKLOG`,
    /// `GOSSIP_MAX_PEERS`, `GOSSIP_MAX_ACTIVE_CONNECTIONS`, `GOSSIP_WRITER_IDLE_TIMEOUT_SECS`,
    /// `GOSSIP_GROUP_AWARE_FORWARDING` (`true`/`false`/`1`/`0`),
    /// `GOSSIP_HEALTH_CHECK_MAX_JITTER_MS`, `GOSSIP_SIGNAL_WINDOW_SECS`,
    /// `GOSSIP_MAX_STORE_ENTRIES`, `GOSSIP_MAX_CLOCK_DRIFT_MS`,
    /// `GOSSIP_EPIDEMIC_EXTRA_PEERS`,
    /// `GOSSIP_GATEWAY_AUTH_TOKEN`, `GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED` (strict boolean),
    /// `GOSSIP_ALLOW_PLAINTEXT_MESH` (strict boolean), `GOSSIP_TLS_AUTO_CERT_DIR`, `GOSSIP_TLS_CA_CERT_PEM`,
    /// `GOSSIP_TLS_CERT_PEM`, `GOSSIP_TLS_KEY_PEM` (paths; any one turns TLS on, a blank one is refused),
    /// `GOSSIP_GATEWAY_A2A` (strict boolean),
    /// `GOSSIP_GATEWAY_A2A_DEFAULT_SKILL` (`ns/name`; a blank value is refused),
    /// `GOSSIP_GATEWAY_CORS_ORIGINS` (comma-separated exact origins; blank = none),
    /// `GOSSIP_REQUIRE_IDENTITY_PROOFS` (strict boolean — it can only weaken a `true` default).
    ///
    /// A set `GOSSIP_*` variable that no reader consumes — misspelt, or a newer release's — is logged once per call at
    /// `warn!` by name and ignored ([`unknown_env_vars`](Self::unknown_env_vars); `deprecations.md` §221): never refused,
    /// so a node rolled back to an older release still starts in a newer release's environment. A variable whose
    /// setting was removed is refused by name ([`REMOVED_SETTINGS`](Self::REMOVED_SETTINGS)).
    pub fn apply_env_overrides(&mut self) -> Result<(), GossipError> {
        for (key, var, ..) in Self::REMOVED_SETTINGS {
            if let Some(v) = env::var_os(var) {
                Self::check_removed(key, var, &v.to_string_lossy())?;
            }
        }
        for var in Self::unknown_env_vars() {
            tracing::warn!("unknown environment variable for the node configuration, ignored: `{var}` (misspelt, or a newer release's)");
        }
        if let Ok(v) = env::var("GOSSIP_BIND_ADDRESS") {
            self.bind_address = v;
        }
        if let Ok(v) = env::var("GOSSIP_ADVERTISE_ADDRESS") {
            self.advertise_address = Some(v);
        }
        if let Ok(v) = env::var("GOSSIP_BIND_PORT") {
            self.bind_port = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_CLUSTER_NAME") {
            self.cluster_name = if v.trim().is_empty() { None } else { Some(v) };
        }
        if let Ok(v) = env::var("GOSSIP_PROPAGATION_WINDOW_SECS") {
            self.propagation_window_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_HEALTH_CHECK_INTERVAL_SECS") {
            self.health_check_interval_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_DEFAULT_TTL") {
            self.default_ttl = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_CONNECTIONS") {
            self.max_connections = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_CONNECTIONS_PER_SOURCE") {
            self.max_connections_per_source = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_WRITER_CHANNEL_DEPTH") {
            self.writer_channel_depth = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_FORWARDING_PEERS") {
            self.max_forwarding_peers = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_RECONNECT_BACKOFF_SECS") {
            self.reconnect_backoff_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GOSSIP_CHANNEL_CAPACITY") {
            self.gossip_channel_capacity = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GOSSIP_ROOM_TIMEOUT_MS") {
            self.gossip_room_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_WAL_ACK_TIMEOUT_MS") {
            self.wal_ack_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_EVIDENCE_ACK_TIMEOUT_MS") {
            self.evidence_ack_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_EVIDENCE_REFUSALS_PER_MINUTE") {
            self.evidence_refusals_per_minute = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_SEEN_ENTRIES") {
            self.max_seen_entries = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_PEER_EVICTION_INTERVALS") {
            self.peer_eviction_intervals = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GOSSIP_SHARDS") {
            self.gossip_shards = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_INTERN_KEYS") {
            self.intern_keys = match v.as_str() {
                "true"  | "1" => true,
                "false" | "0" => false,
                _ => return Err(GossipError::InvalidField {
                    field:  "GOSSIP_INTERN_KEYS",
                    reason: format!("must be 'true', 'false', '1', or '0', got '{v}'"),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_INTERN_MAX_KEYS") {
            self.intern_max_keys = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_BOOTSTRAP_PEERS") {
            let peers: Result<Vec<NodeId>, _> = v
                .split(',')
                .map(|s| s.trim().parse::<NodeId>())
                .collect();
            self.bootstrap_peers = peers.map_err(|e| GossipError::InvalidField {
                field:  "GOSSIP_BOOTSTRAP_PEERS",
                reason: e.to_string(),
            })?;
        }
        if let Ok(v) = env::var("GOSSIP_PING_PEER_SAMPLE_SIZE") {
            self.ping_peer_sample_size = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_TCP_ACCEPT_BACKLOG") {
            self.tcp_accept_backlog = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_PEERS") {
            self.max_peers = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_WRITER_IDLE_TIMEOUT_SECS") {
            self.writer_idle_timeout_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_HANDSHAKE_TIMEOUT_MS") {
            self.handshake_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_INBOUND_IDLE_TIMEOUT_SECS") {
            self.inbound_idle_timeout_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_PEER_READ_STALL_TIMEOUT_MS") {
            self.peer_read_stall_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_PEER_WRITE_STALL_TIMEOUT_MS") {
            self.peer_write_stall_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_PEER_MIN_RATE_BYTES_PER_SEC") {
            self.peer_min_rate_bytes_per_sec = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_ACTIVE_CONNECTIONS") {
            self.max_active_connections = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_FANOUT") {
            self.gossip_fanout = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_CONTROL_LANE") {
            self.control_lane = match v.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err(GossipError::InvalidField {
                    field:  "GOSSIP_CONTROL_LANE",
                    reason: "must be true/false/1/0".into(),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_FAILURE_DETECTOR") {
            self.swim_failure_detector = match v.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err(GossipError::InvalidField {
                    field:  "GOSSIP_SWIM_FAILURE_DETECTOR",
                    reason: "must be true/false/1/0".into(),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_UDP_PORT") {
            self.swim_udp_port = Some(v.parse().map_err(GossipError::Parse)?);
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_PROBE_INTERVAL_MS") {
            self.swim_probe_interval_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_PROBE_TIMEOUT_MS") {
            self.swim_probe_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_INDIRECT_PROBES") {
            self.swim_indirect_probes = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_GOSSIP_UPDATES") {
            self.swim_gossip_updates = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_SWIM_SUSPICION_TIMEOUT_MS") {
            self.swim_suspicion_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GROUP_AWARE_FORWARDING") {
            self.group_aware_forwarding = match v.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err(GossipError::InvalidField {
                    field:  "GOSSIP_GROUP_AWARE_FORWARDING",
                    reason: "must be true/false/1/0".into(),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_HEALTH_CHECK_MAX_JITTER_MS") {
            self.health_check_max_jitter_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_SIGNAL_WINDOW_SECS") {
            self.signal_window_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_STORE_ENTRIES") {
            self.max_store_entries = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_CLOCK_DRIFT_MS") {
            self.max_clock_drift_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_EPIDEMIC_EXTRA_PEERS") {
            self.epidemic_extra_peers = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_CONCURRENT_BULK_HANDLERS") {
            self.max_concurrent_bulk_handlers = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_BULK_PAYLOAD_BYTES") {
            self.max_bulk_payload_bytes = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_INBOUND_FRAMES_PER_SEC") {
            self.max_inbound_frames_per_sec = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_RATE_OBSERVATION") {
            self.rate_observation_enabled = matches!(v.as_str(), "1" | "true" | "TRUE" | "yes");
        }
        if let Ok(v) = env::var("GOSSIP_RATE_AGGREGATE_THRESHOLD_FPS") {
            self.rate_aggregate_threshold_fps = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_AUDIT_WITNESS_SECS") {
            self.audit_witness_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_EMERGENT_DETECTORS") {
            self.emergent_detectors_enabled = matches!(v.as_str(), "1" | "true" | "TRUE" | "yes");
        }
        if let Ok(v) = env::var("GOSSIP_REQUIRE_IDENTITY_PROOFS") {
            // Strict (post-360 plan row S): the default is `true`, so this variable can only weaken it,
            // and a typo must not be read as the opt-out.
            self.require_identity_proofs = match v.trim() {
                "1" | "true" | "TRUE" | "yes" => true,
                "0" | "false" | "FALSE" | "no" => false,
                other => return Err(GossipError::InvalidField {
                    field:  "require_identity_proofs",
                    reason: format!("GOSSIP_REQUIRE_IDENTITY_PROOFS={other:?} is not one of true/false/1/0/yes/no"),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_MEMBERSHIP_COOLDOWN_SECS") {
            self.membership_cooldown_secs = Some(v.parse().map_err(GossipError::Parse)?);
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_IDENTITY_ISSUER") {
            self.gateway_identity_issuer = Some(v);
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAYS") {
            let named: Result<Vec<NodeId>, _> = v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::parse).collect();
            self.gateways = Some(named.map_err(|e| GossipError::InvalidField { field: "GOSSIP_GATEWAYS", reason: e.to_string() })?);
        }
        if let Ok(v) = env::var("GOSSIP_CONTROL_MAX_STALENESS_MS") {
            self.control_max_staleness_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_CONTROL_MIN_PEERS_HEARD") {
            self.control_min_peers_heard = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_NAMED_TOKENS") {
            self.gateway_named_tokens = parse_named_tokens_env(&v)?;
        }
        if let Ok(v) = env::var("GOSSIP_PROTECTED_RPC_KINDS") {
            self.protected_rpc_kinds = v
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
        if let Ok(v) = env::var("GOSSIP_EGRESS_CREDENTIALS") {
            self.egress_credentials = parse_egress_credentials_env(&v)?;
        }
        if let Ok(v) = env::var("GOSSIP_PROFILE") {
            self.profile = Some(v);
        }
        if let Ok(v) = env::var("GOSSIP_CONSENSUS_REQUIRE_ELECTORATE") {
            self.consensus_require_electorate = matches!(v.trim(), "1" | "true" | "yes" | "on");
        }
        if let Ok(v) = env::var("GOSSIP_CONSENSUS_RECORD_ACCEPTANCE_GROUP") {
            self.consensus_record_acceptance_group = matches!(v.trim(), "1" | "true" | "yes" | "on");
        }
        if let Ok(v) = env::var("GOSSIP_CONSENSUS_ELECTORATE") {
            let v = v.trim();
            self.consensus_electorate = (!v.is_empty()).then(|| v.to_string());
        }
        if let Ok(v) = env::var("GOSSIP_DOMAIN_PROFILE") {
            self.domain_profile = v.parse().map_err(|reason| GossipError::InvalidField {
                field:  "domain_profile",
                reason,
            })?;
        }
        if let Ok(v) = env::var("GOSSIP_LOCALITY_PATH") {
            self.locality_path = v
                .split('/')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
        }
        if let Ok(v) = env::var("GOSSIP_HTTP_PORT") {
            self.http_port = Some(v.parse().map_err(GossipError::Parse)?);
        }
        if let Ok(v) = env::var("GOSSIP_HTTP_ADDR") {
            self.http_addr = v;
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_AUTH_TOKEN") {
            self.gateway_auth_token = Some(v);
        }
        if let Ok(v) = env::var("GOSSIP_MEMBERSHIP_AUTHORITIES") {
            self.membership_authorities = listed(&v);
        }
        if let Ok(v) = env::var("GOSSIP_CAPABILITY_AUTHORITIES") {
            self.capability_authorities = listed(&v);
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_CORS_ORIGINS") {
            self.gateway_cors_origins = listed(&v);
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_MAX_CONNECTIONS") {
            self.gateway_max_connections = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_MINT_CALL_MANDATES") {
            self.gateway_mint_call_mandates = match v.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                other => return Err(GossipError::InvalidField { field: "gateway_mint_call_mandates", reason: format!("GOSSIP_GATEWAY_MINT_CALL_MANDATES must be true/false/1/0, got {other:?}") }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_COLLECT_EXPIRED_RECORDS") {
            self.collect_expired_records = match v.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                other => return Err(GossipError::InvalidField { field: "collect_expired_records", reason: format!("GOSSIP_COLLECT_EXPIRED_RECORDS must be true/false/1/0, got {other:?}") }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_CALL_MANDATE_TTL_SECS") {
            self.call_mandate_ttl_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_CANCEL_ANSWER_TIMEOUT_MS") {
            self.cancel_answer_timeout_ms = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_MAX_DRAIN_SECS") {
            self.max_drain_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GRANT_RETENTION_SECS") {
            self.grant_retention_secs = v.parse().map_err(GossipError::Parse)?;
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED") {
            // Strict, unlike the diagnostic toggles above: this one waives a security refusal, so a
            // typo must not be read as either answer.
            self.gateway_allow_unauthenticated = match v.trim() {
                "1" | "true" | "TRUE" | "yes" => true,
                "0" | "false" | "FALSE" | "no" => false,
                other => return Err(GossipError::InvalidField {
                    field:  "gateway_allow_unauthenticated",
                    reason: format!("GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED={other:?} is not one of true/false/1/0/yes/no"),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_ALLOW_PLAINTEXT_MESH") {
            // Strict: it waives a security refusal, so a typo must not be read as either answer.
            self.allow_plaintext_mesh = match v.trim() {
                "1" | "true" | "TRUE" | "yes" => true,
                "0" | "false" | "FALSE" | "no" => false,
                other => return Err(GossipError::InvalidField {
                    field:  "allow_plaintext_mesh",
                    reason: format!("GOSSIP_ALLOW_PLAINTEXT_MESH={other:?} is not one of true/false/1/0/yes/no"),
                }),
            };
        }
        // Each names one field of `[tls]` and turns TLS on, over what a file says or with no file at all. A blank one is
        // refused: read as "no TLS" it would take away what the file asked for, and read as a path it is the working
        // directory.
        type Set = fn(&mut TlsConfig, PathBuf);
        let mut tls = self.tls.clone();
        let paths: [(&str, Result<String, env::VarError>, Set); 4] = [
            ("GOSSIP_TLS_AUTO_CERT_DIR", env::var("GOSSIP_TLS_AUTO_CERT_DIR"), |t, p| t.auto_cert_dir = p),
            ("GOSSIP_TLS_CA_CERT_PEM", env::var("GOSSIP_TLS_CA_CERT_PEM"), |t, p| t.ca_cert_pem = Some(p)),
            ("GOSSIP_TLS_CERT_PEM", env::var("GOSSIP_TLS_CERT_PEM"), |t, p| t.cert_pem = Some(p)),
            ("GOSSIP_TLS_KEY_PEM", env::var("GOSSIP_TLS_KEY_PEM"), |t, p| t.key_pem = Some(p)),
        ];
        for (var, value, set) in paths {
            if let Ok(v) = value {
                if v.trim().is_empty() {
                    return Err(GossipError::InvalidField { field: "tls", reason: format!("{var} is set and blank; name a path, or unset it") });
                }
                set(tls.get_or_insert_with(TlsConfig::default), PathBuf::from(v));
            }
        }
        self.tls = tls;
        if let Ok(v) = env::var("GOSSIP_GATEWAY_A2A") {
            // Strict: it opens a surface that admits an anonymous caller, so a typo must not be read
            // as either answer.
            self.gateway_a2a = match v.trim() {
                "1" | "true" | "TRUE" | "yes" => true,
                "0" | "false" | "FALSE" | "no" => false,
                other => return Err(GossipError::InvalidField {
                    field:  "gateway_a2a",
                    reason: format!("GOSSIP_GATEWAY_A2A={other:?} is not one of true/false/1/0/yes/no"),
                }),
            };
        }
        if let Ok(v) = env::var("GOSSIP_GATEWAY_A2A_DEFAULT_SKILL") {
            // Strict: a blank is refused, never read as unset — the operator meant to name a skill, and a stock
            // client would otherwise go on being refused with nothing to say why. Its shape is `start()`'s to
            // refuse (`capability_name_problem`, in the crate that owns skill names).
            let v = v.trim();
            if v.is_empty() {
                return Err(GossipError::InvalidField {
                    field:  "gateway_a2a_default_skill",
                    reason: "GOSSIP_GATEWAY_A2A_DEFAULT_SKILL is set but blank: name a skill as \"ns/name\", or unset it".into(),
                });
            }
            self.gateway_a2a_default_skill = Some(v.to_string());
        }
        Ok(())
    }

    /// The keys a configuration file's `text` sets that `parsed` — the configuration read from that same text — does not
    /// read, dotted as `mycelium doctor` dots a file's keys (`swim_probe_intervall_ms`,
    /// `persistence.snapshot_intervall_secs`, `egress_credentials[0].nmae`),
    /// each table's keys in sorted order. Pure: it logs nothing.
    ///
    /// A key is known when the parsed configuration writes it back: every field of `GossipConfig` and its tables
    /// serialises under the name it deserialises from (no field is skipped, renamed or aliased), and a table the file
    /// writes as a map (`topology_policies`) writes its entries back. A value whose written form is not a table is not
    /// descended into, so no key below it is reported. In a build without `compliance` an `[oidc]` table is held opaque
    /// (`OidcNotInBuild`, which `start()` refuses by name) and its keys are not reported. Empty when the text does not
    /// parse as TOML or the configuration does not serialise.
    ///
    /// The node **warns** about these keys and keeps loading (`deprecations.md` §221): a configuration written for a
    /// newer release must still start a node rolled back to an older one. The tables that refuse an unknown key
    /// (`[authority]`, `[[mcp_bridge]]`, `[[gateway_consent_principals]]`) fail the parse before this is reached.
    pub fn unknown_keys(text: &str, parsed: &GossipConfig) -> Vec<String> {
        Self::unknown_entries(text, parsed).into_iter().map(|e| e.path).collect()
    }

    /// [`unknown_keys`](Self::unknown_keys), each with its own key and value: a dotted path cannot be read back into
    /// them, since a key may hold a dot and a table may sit in an array.
    fn unknown_entries(text: &str, parsed: &GossipConfig) -> Vec<UnknownEntry> {
        fn walk(prefix: &str, file: &toml::Value, known: &toml::Value, out: &mut Vec<UnknownEntry>) {
            match (file, known) {
                (toml::Value::Table(f), toml::Value::Table(k)) => {
                    for (key, fv) in f {
                        let path = if prefix.is_empty() { key.clone() } else { format!("{prefix}.{key}") };
                        #[cfg(not(feature = "compliance"))]
                        if path == "oidc" {
                            continue;
                        }
                        match k.get(key) {
                            Some(kv) => walk(&path, fv, kv, out),
                            None => out.push(UnknownEntry { path, key: key.clone(), value: fv.clone() }),
                        }
                    }
                }
                (toml::Value::Array(fa), toml::Value::Array(ka)) => {
                    for (i, (fv, kv)) in fa.iter().zip(ka).enumerate() {
                        walk(&format!("{prefix}[{i}]"), fv, kv, out);
                    }
                }
                _ => {}
            }
        }
        let Ok(file) = text.parse::<toml::Value>() else { return Vec::new() };
        let Ok(known) = toml::Value::try_from(parsed) else { return Vec::new() };
        let mut out = Vec::new();
        walk("", &file, &known, &mut out);
        out
    }

    /// Parses a configuration file's text — no environment applied, not validated — and returns the configuration with
    /// the keys it does not read ([`unknown_keys`](Self::unknown_keys)), each logged once at `warn!` with its dotted
    /// path. An unknown key is warned about, never refused (`deprecations.md` §221); a key whose setting was removed is
    /// refused by name ([`REMOVED_SETTINGS`](Self::REMOVED_SETTINGS)), and is not in the list. Read by
    /// [`load_from_file`](Self::load_from_file) and by `mycelium doctor`, which reports the list.
    pub fn parse_file_text(text: &str) -> Result<(Self, Vec<String>), GossipError> {
        let config: Self = toml::from_str(text).map_err(GossipError::Toml)?;
        // In any table this node reads, not only the root: a key written after a table header belongs to that table, and
        // asks for the same thing. (Not in a table nothing here reads, which may be the application's.)
        let (removed, unknown): (Vec<_>, Vec<_>) =
            Self::unknown_entries(text, &config).into_iter().partition(|e| Self::REMOVED_SETTINGS.iter().any(|(k, ..)| *k == e.key));
        for e in &removed {
            if let Some((key, ..)) = Self::REMOVED_SETTINGS.iter().find(|(k, ..)| *k == e.key) {
                let shown = e.value.as_str().map(str::to_string).unwrap_or_else(|| e.value.to_string());
                Self::check_removed(key, &e.path, &shown)?;
            }
        }
        let unknown: Vec<String> = unknown.into_iter().map(|e| e.path).collect();
        for key in &unknown {
            tracing::warn!("unknown key in the node configuration, ignored: `{key}` (misspelt, or a newer release's)");
        }
        Ok((config, unknown))
    }

    /// Loads configuration from a TOML file, then applies environment variable
    /// overrides via [`apply_env_overrides`](Self::apply_env_overrides).
    ///
    /// Bootstrap peer addresses in the TOML file are validated at deserialise time
    /// via [`NodeId`]'s custom `Deserialize` implementation. A key the configuration does not read is logged at
    /// `warn!` with its dotted path and ignored ([`parse_file_text`](Self::parse_file_text)).
    pub fn load_from_file<P: AsRef<Path>>(path: P) -> Result<Self, GossipError> {
        let config_str = fs::read_to_string(path).map_err(GossipError::Io)?;
        let (mut config, _unknown) = Self::parse_file_text(&config_str)?;
        config.apply_env_overrides()?;
        config.validate()?;
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node_id::NodeId;

    /// **The default requires identity proofs** (post-360 plan row S), pinned with its reason.
    ///
    /// The default was flipped to `true` on 2026-09-23 and reverted on 2026-09-24 after an
    /// intermittent Docker leader-election failure (S12) that was **wrongly blamed on it**: the flag is
    /// inert without TLS, and those nodes configure none. The hazard the revert named — identity and
    /// proof arriving as two independent gossip messages — was real and is removed by construction by
    /// Phase 3b's sealed record (`sys/identity-signed/{node}`, every TLS node since 2.14.0), which is
    /// the one form accepted under the flag. What the default closes is the identity-poisoning
    /// residual rows F and Q stated: a member writing a bare key list into another node's identity
    /// reached the verify-only history set and, on a legacy certificate, signed as that node
    /// (`lib_tests::identity_proof_default`). `false` remains an explicit opt-out
    /// (`docs/guide/deprecations.md` §41). Seen failing first on 4251d50a.
    #[test]
    fn the_default_requires_identity_proofs() {
        assert!(
            GossipConfig::default().require_identity_proofs,
            "identity proofs are required by default since row S — see this test's doc",
        );
    }

    /// A configuration file that never names the field gets the default, not `bool::default()`.
    /// The field carried a field-level `#[serde(default)]`, which serde resolves to `false` for a
    /// `bool` whatever `GossipConfig::default()` says — so flipping `Default` alone would have left
    /// every TOML-configured node (the `mycelium` binary, the examples, the Docker suites) on `false`.
    /// An explicit `false` is still honoured: it is the opt-out. Seen failing first on 4251d50a.
    #[test]
    fn a_config_file_that_never_names_identity_proofs_requires_them() {
        let silent: GossipConfig = toml::from_str("bind_port = 7000\n").expect("parses");
        assert!(silent.require_identity_proofs, "a file that says nothing gets the default (true)");
        let opted_out: GossipConfig = toml::from_str("require_identity_proofs = false\n").expect("parses");
        assert!(!opted_out.require_identity_proofs, "an explicit false opts out");
    }

    /// The environment override is a strict boolean now that it can only *weaken* the default: a
    /// typo (`off`, `flase`) used to be read as `false` and silently turn the check off. `0`,
    /// `false`, `no` opt out; `1`, `true`, `yes` keep it; anything else refuses by name. Seen failing
    /// first on 4251d50a.
    #[test]
    fn the_identity_proofs_setting_parses_strictly_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_REQUIRE_IDENTITY_PROOFS";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        for (v, want) in [("1", true), ("true", true), ("TRUE", true), ("yes", true), ("0", false), ("false", false), ("FALSE", false), ("no", false)] {
            set_test_env(&_lock, var, Some(v));
            let mut cfg = GossipConfig::default();
            cfg.apply_env_overrides().expect("a boolean applies");
            assert_eq!(cfg.require_identity_proofs, want, "{v}");
        }
        for typo in ["off", "flase", ""] {
            set_test_env(&_lock, var, Some(typo));
            let err = GossipConfig::default().apply_env_overrides().expect_err("a typo refuses");
            assert!(matches!(err, GossipError::InvalidField { field: "require_identity_proofs", .. }), "{typo:?}: {err}");
        }
    }

    /// **`GOSSIP_CONTROL_LANE` sets `control_lane`** (B1): `true`/`1` on, `false`/`0` off, anything else
    /// refused by name; unset leaves the default, on. Seen failing first with the variable not read.
    #[test]
    fn the_control_lane_setting_parses_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_CONTROL_LANE";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        set_test_env(&_lock, var, None);
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides().unwrap();
        assert!(cfg.control_lane, "on by default");
        for (v, want) in [("1", true), ("true", true), ("0", false), ("false", false)] {
            set_test_env(&_lock, var, Some(v));
            let mut cfg = GossipConfig::default();
            cfg.control_lane = !want;
            cfg.apply_env_overrides().expect("a boolean applies");
            assert_eq!(cfg.control_lane, want, "{v}");
        }
        set_test_env(&_lock, var, Some("off"));
        let err = GossipConfig::default().apply_env_overrides().expect_err("a typo refuses");
        assert!(matches!(err, GossipError::InvalidField { field: "GOSSIP_CONTROL_LANE", .. }), "{err}");
    }

    // ── WS-B M4 fan-out resolution ────────────────────────────────────────

    #[test]
    fn auto_fanout_keeps_small_clusters_full_mesh() {
        // known ≤ AUTO_FANOUT_FLOOR → keep every known peer (no bounding).
        for known in 0..=AUTO_FANOUT_FLOOR {
            assert_eq!(resolved_fanout(0, 0, known), known, "known={known} should be full mesh");
        }
    }

    #[test]
    fn auto_fanout_grows_logarithmically_for_large_clusters() {
        // 2·⌈log2 N⌉, floored at 8, capped at N.
        assert_eq!(resolved_fanout(0, 0, 16), 8);   // 2·4 = 8
        assert_eq!(resolved_fanout(0, 0, 100), 14); // 2·7 = 14
        assert_eq!(resolved_fanout(0, 0, 1000), 20);// 2·10 = 20
        // Always far below N — this is the O(N²)→O(N·k) win.
        assert!(resolved_fanout(0, 0, 100) < 100);
        assert!(resolved_fanout(0, 0, 1000) < 1000);
    }

    #[test]
    fn explicit_fanout_overrides_auto_but_caps_at_known() {
        assert_eq!(resolved_fanout(5, 0, 100), 5);
        assert_eq!(resolved_fanout(50, 0, 12), 12); // can't exceed known peers
    }

    #[test]
    fn max_active_connections_is_a_hard_ceiling() {
        assert_eq!(resolved_fanout(0, 10, 100), 10); // auto would be 14, ceiling wins
        assert_eq!(resolved_fanout(30, 10, 100), 10);// explicit 30, ceiling wins
        assert_eq!(resolved_fanout(0, 100, 100), 14);// ceiling above auto → auto wins
    }

    #[test]
    fn fanout_is_zero_only_with_no_known_peers() {
        assert_eq!(resolved_fanout(0, 0, 0), 0);
        assert_eq!(resolved_fanout(0, 0, 1), 1);
        assert_eq!(resolved_fanout(8, 0, 0), 0);
    }

    // ── WS3 egress policy gate ────────────────────────────────────────────

    /// A redirect is a destination (realignment repairs R3): the target host is checked like a
    /// first URL, the hop count is capped, and an https → http downgrade is refused even when the
    /// list permits everything.
    #[test]
    fn a_redirect_is_checked_like_a_destination() {
        let open = EgressPolicy::default();
        let closed = EgressPolicy { allow_hosts: vec!["api.example.com".into()] };
        assert!(open.redirect_verdict(1, "http", "http", Some("anywhere.example")).is_ok());
        assert!(closed.redirect_verdict(1, "https", "https", Some("api.example.com")).is_ok());
        assert!(closed.redirect_verdict(1, "https", "https", Some("evil.example")).unwrap_err().contains("evil.example"));
        assert!(open.redirect_verdict(1, "https", "http", Some("anywhere.example")).is_err(), "a downgrade is refused even on an open list");
        assert!(open.redirect_verdict(1, "HTTPS", "Http", Some("a")).is_err(), "case-insensitively");
        assert!(open.redirect_verdict(1, "http", "https", Some("a")).is_ok(), "an upgrade is fine");
        assert!(open.redirect_verdict(EgressPolicy::MAX_REDIRECT_HOPS, "http", "http", Some("a")).is_ok());
        assert!(open.redirect_verdict(EgressPolicy::MAX_REDIRECT_HOPS + 1, "http", "http", Some("a")).is_err());
        assert!(open.redirect_verdict(1, "http", "http", None).is_err(), "no host, no redirect");
    }

    #[test]
    fn egress_empty_allowlist_permits_all() {
        let p = EgressPolicy::default();
        assert!(p.permits_host("anything.example.com"));
        assert!(p.permits_url("http://10.0.0.1:8080/x"));
    }

    #[test]
    fn egress_exact_and_suffix_matching() {
        let p = EgressPolicy { allow_hosts: vec!["api.example.com".into(), ".internal".into()] };
        // exact
        assert!(p.permits_host("api.example.com"));
        assert!(!p.permits_host("evil.example.com"));
        // suffix / subdomain
        assert!(p.permits_host("internal"));
        assert!(p.permits_host("svc.internal"));
        assert!(p.permits_host("a.b.internal"));
        assert!(!p.permits_host("internal.evil.com"));
        // case-insensitive
        assert!(p.permits_host("API.EXAMPLE.COM"));
    }

    #[test]
    fn egress_url_host_extraction_and_fail_closed() {
        let p = EgressPolicy { allow_hosts: vec!["allowed.host".into()] };
        assert!(p.permits_url("https://allowed.host/path?q=1"));
        assert!(p.permits_url("http://user:pw@allowed.host:8443/x"));
        assert!(!p.permits_url("http://blocked.host/x"));
        // Unparseable host under a non-empty allowlist → denied (fail closed).
        assert!(!p.permits_url("not a url"));
        assert!(!p.permits_url("http:///nohost"));
    }

    /// **Realignment repairs R4 (the review's strongest egress finding).** The gate must read the
    /// same host from a URL that the HTTP client dials. reqwest parses with the WHATWG `url` crate,
    /// which treats a backslash as `/` in an http(s) authority, strips tabs and newlines, and maps IDNA
    /// forms; the hand-rolled parser did none of that, so `http://evil.example\@allowed.example/`
    /// was gated as `allowed.example` and dialled as `evil.example`. Every vector here must agree
    /// with the client's parser exactly — the client's host is the reference, not an expectation
    /// written by hand.
    #[test]
    fn the_gate_reads_the_host_the_client_dials() {
        let vectors = [
            "http://evil.example\\@allowed.example/mcp",
            "http://evil.example\\.allowed.example/",
            "https://evil.example\\@allowed.example:8443/x",
            "http://allowed.example@evil.example/",
            "http://u:p@evil.example:9000/p?x#y",
            "http://evil.example#@allowed.example/",
            "http://evil.example?@allowed.example/",
            "http://evil\t.example/",
            "http://evil.exa\nmple/",
            "http://ALLOWED.Example/",
            "http://allowed\u{3002}example/",
            "http://ex\u{0430}mple.com/",
            "http://[::1]:8080/p",
            "http://127.0.0.1:9/",
            "http:///nohost",
            "s3://bucket/prefix",
        ];
        for v in vectors {
            let client = url::Url::parse(v).ok().and_then(|u| match u.host() {
                Some(url::Host::Domain(d)) => Some(d.to_string()),
                Some(url::Host::Ipv4(a)) => Some(a.to_string()),
                Some(url::Host::Ipv6(a)) => Some(a.to_string()),
                None => None,
            });
            assert_eq!(host_of_url(v), client, "the gate and the client disagree on {v:?}");
        }
        let p = EgressPolicy { allow_hosts: vec!["allowed.example".into(), ".allowed.example".into()] };
        assert!(!p.permits_url("http://evil.example\\@allowed.example/mcp"), "the userinfo trick is refused");
        assert!(!p.permits_url("http://evil.example\\.allowed.example/"), "the suffix trick is refused");
        assert!(p.permits_url("http://allowed.example/"));
    }

    // ── Declared MCP bridges: `[[mcp_bridge]]` ────────────────────────────────

    /// **`[[mcp_bridge]]` loads, and each malformed entry is refused by index and by rule** — never by the URL's path
    /// or query, nor by the `credential` string. Refused: an unknown key (at parse), a scheme other than http(s), a
    /// URL with no host or with a user or password, a host the allow-list denies, a credential that names no binding
    /// or a binding that would not attach to the URL, a probe interval outside `1..=3600`, and a URL listed twice.
    /// Seen failing first: `validate()` accepted every one.
    #[test]
    fn mcp_bridge_entries_load_and_malformed_ones_are_refused_by_index() {
        let cfg: GossipConfig = toml::from_str(
            "[[egress_credentials]]\nname = \"docs-mcp\"\nhost = \"127.0.0.1\"\nport = 8500\nform = \"header\"\nheader = \"x-api-key\"\nvalue_env = \"DOCS_MCP_KEY\"\n\n\
             [[mcp_bridge]]\nurl = \"http://127.0.0.1:8500/mcp\"\ncredential = \"docs-mcp\"\n\n\
             [[mcp_bridge]]\nurl = \"https://tools.example/mcp\"\nprobe_interval_secs = 60\n",
        )
        .expect("parses");
        cfg.validate().expect("two well-formed bridges validate");
        assert_eq!(cfg.mcp_bridge.len(), 2);
        assert_eq!(cfg.mcp_bridge[0].credential.as_deref(), Some("docs-mcp"));
        assert_eq!(cfg.mcp_bridge[0].probe_interval_secs, DEFAULT_MCP_BRIDGE_PROBE_SECS);
        assert_eq!(cfg.mcp_bridge[1].probe_interval_secs, 60);

        let unknown = toml::from_str::<GossipConfig>("[[mcp_bridge]]\nurl = \"http://127.0.0.1:8500/mcp\"\nheader = \"x\"\n")
            .expect_err("an unknown key is refused at load")
            .to_string();
        assert!(unknown.contains("header"), "the unknown key is named: {unknown}");

        const SECRET: &str = "s3cr3t-pasted";
        let refused = |edit: &dyn Fn(&mut GossipConfig), needle: &str| {
            let mut c = cfg.clone();
            edit(&mut c);
            let e = c.validate().expect_err(needle).to_string();
            assert!(e.contains("mcp_bridge") && e.contains(needle), "{needle}: {e}");
            assert!(!e.contains(SECRET), "a refusal never echoes the url's path or query or the credential: {e}");
        };
        refused(&|c| c.mcp_bridge[1].url = format!("ftp://tools.example/{SECRET}"), "[1] the url's scheme must be http or https");
        refused(&|c| c.mcp_bridge[1].url = format!("unix:/run/{SECRET}"), "[1] the url's scheme must be http or https");
        refused(&|c| c.mcp_bridge[1].url = "not a url".into(), "[1] the url does not parse");
        refused(&|c| c.mcp_bridge[1].url = format!("https://user:{SECRET}@tools.example/mcp"), "[1] the url carries a user or password");
        refused(&|c| {
            c.egress = EgressPolicy { allow_hosts: vec!["127.0.0.1".into()] };
            c.mcp_bridge[1].url = format!("https://tools.example/mcp?key={SECRET}");
        }, "[1] egress.allow_hosts does not permit the url's host `tools.example`");
        refused(&|c| c.mcp_bridge[1].credential = Some(SECRET.into()), "[1] `credential` names no [[egress_credentials]] binding");
        refused(&|c| c.mcp_bridge[0].url = "http://127.0.0.1:8501/mcp".into(), "[0] credential `docs-mcp` is not bound to 127.0.0.1 on that port");
        refused(&|c| c.mcp_bridge[1].probe_interval_secs = 0, "[1] probe_interval_secs must be 1..=3600");
        refused(&|c| c.mcp_bridge[1].probe_interval_secs = 3_601, "[1] probe_interval_secs must be 1..=3600");
        refused(&|c| c.mcp_bridge[1].url = c.mcp_bridge[0].url.clone(), "[1] the same url as mcp_bridge[0]");
        // #905's review, 6: one server however the URL is spelled — case, the default port, a query or fragment.
        refused(&|c| {
            c.mcp_bridge[0] = McpBridgeConfig::new("https://tools.example/mcp");
            c.mcp_bridge[1].url = format!("HTTPS://Tools.EXAMPLE:443/mcp?k={SECRET}#f");
        }, "[1] the same url as mcp_bridge[0]");
    }

    // ── Post-360 plan row L: credential bindings ──────────────────────────────

    fn bearer_binding(name: &str, host: &str) -> CredentialBinding {
        CredentialBinding {
            name: name.into(),
            host: host.into(),
            path_prefix: None,
            form: CredentialForm::Bearer,
            header: None,
            username: None,
            value_env: Some("MYCELIUM_ROW_L_VAR".into()),
            value_file: None,
            allow_plaintext: false,
            port: None,
        }
    }

    /// Row L's review, finding 3: a binding names a port when it sets one, and a loopback binding must
    /// set one — on loopback every port is a different local process.
    #[test]
    fn a_binding_matches_its_port_and_a_loopback_binding_must_name_one() {
        let mut b = bearer_binding("m", "api.example.com");
        b.port = Some(8443);
        assert!(b.authorises_url("https://api.example.com:8443/").is_ok());
        assert!(b.authorises_url("https://api.example.com/").is_err(), "443 is not 8443");
        b.port = Some(443);
        assert!(b.authorises_url("https://api.example.com/").is_ok(), "the scheme's default port");
        for host in ["localhost", "127.0.0.1", "127.9.9.9", "[::1]"] {
            let mut c = GossipConfig::default();
            c.egress_credentials = vec![bearer_binding("l", host)];
            let e = c.validate().unwrap_err().to_string();
            assert!(e.contains("port"), "{host}: {e}");
            c.egress_credentials[0].port = Some(11434);
            c.validate().unwrap_or_else(|e| panic!("{host} with a port: {e}"));
        }
        let env = parse_egress_credentials_env("o|localhost:11434/v1|bearer|env:K;s|[::1]:8080|bearer|env:K;r|api.example.com|bearer|env:K").unwrap();
        assert_eq!((env[0].host.as_str(), env[0].port, env[0].path_prefix.as_deref()), ("localhost", Some(11434), Some("/v1")));
        assert_eq!((env[1].host.as_str(), env[1].port), ("[::1]", Some(8080)));
        assert_eq!(env[2].port, None);
    }

    /// Row L's re-review: the loopback-port rule is not defeated by the host's spelling — a trailing dot,
    /// an IPv4-mapped loopback, the unspecified addresses (which reach this host) all need `port`. Seen
    /// failing first: each validated without one.
    #[test]
    fn every_spelling_of_this_host_needs_a_port() {
        for host in ["localhost.", "LOCALHOST", "[::ffff:127.0.0.1]", "0.0.0.0", "[::]", "api.localhost"] {
            let mut c = GossipConfig::default();
            c.egress_credentials = vec![bearer_binding("l", host)];
            let e = c.validate().map(|_| "validated".to_string()).unwrap_or_else(|e| e.to_string());
            assert!(e.contains("port"), "{host}: {e}");
            c.egress_credentials[0].port = Some(8080);
            c.validate().unwrap_or_else(|e| panic!("{host} with a port: {e}"));
        }
    }

    /// Row L's re-review: a secret pasted into `name` is not echoed by an env refusal (the entry is
    /// named by index alone), and a binding's `Debug` hides where its value comes from. Seen failing
    /// first: the env refusal printed the name, the `Debug` the variable and the path.
    #[test]
    fn neither_an_env_refusal_nor_a_bindings_debug_prints_a_pasted_secret() {
        const S: &str = "sk-live-pasted-into-name-9f";
        let e = parse_egress_credentials_env(&format!("{S}|api.example.com|bearer")).unwrap_err();
        assert!(!e.to_string().contains(S) && e.to_string().contains("entry 0"), "{e}");
        let mut b = bearer_binding("m", "api.example.com");
        b.value_env = Some(S.into());
        assert!(!format!("{b:?}").contains(S), "{b:?}");
        b.value_env = None;
        b.value_file = Some(S.into());
        assert!(!format!("{b:?}").contains(S), "{b:?}");
        let mut c = GossipConfig::default();
        c.egress_credentials = vec![b];
        assert!(!format!("{c:?}").contains(S));
    }

    /// Row L's review, finding 2: a refusal never echoes a raw field that could hold a value — a secret
    /// pasted into the env variable's source or form field, or into `host`, is named by entry, not shown.
    #[test]
    fn a_refusal_never_echoes_a_field_that_could_hold_the_value() {
        const S: &str = "sk-live-0a1b2c3d4e5f-row-L";
        for entry in [format!("m|api.example.com|bearer|{S}"), format!("m|api.example.com|{S}|env:K"), format!("m|api.example.com|bearer|env:K|{S}"), format!("m|{S}")] {
            let e = parse_egress_credentials_env(&entry).unwrap_err();
            for shown in [e.to_string(), format!("{e:?}")] {
                assert!(!shown.contains(S), "{entry}: {shown}");
                assert!(shown.contains("entry 0"), "{entry}: names the entry: {shown}");
            }
        }
        let mut c = GossipConfig::default();
        c.egress_credentials = vec![bearer_binding("m", &format!("https://{S}"))];
        let e = c.validate().unwrap_err();
        for shown in [e.to_string(), format!("{e:?}")] {
            assert!(!shown.contains(S) && shown.contains("[0]") && shown.contains("`m`"), "{shown}");
        }
        let mut b = bearer_binding("m", "api.example.com");
        b.header = Some(format!("Bearer {S}"));
        b.form = CredentialForm::Header;
        let e = b.validate(&EgressPolicy::default()).unwrap_err();
        assert!(!e.contains(S), "{e}");
    }

    /// A binding authorises its host exactly — never a suffix or a look-alike — under its prefix, over
    /// https (or to loopback, or with `allow_plaintext`).
    #[test]
    fn a_binding_authorises_its_host_exactly_under_its_prefix_over_https() {
        let mut b = bearer_binding("m", "api.example.com");
        assert!(b.authorises_url("https://api.example.com/v1/chat").is_ok());
        assert!(b.authorises_url("https://API.Example.com/").is_ok(), "case-insensitive");
        for denied in [
            "https://evil.example.com/",
            "https://api.example.com.evil.net/",
            "https://x.api.example.com/",
            "https://evil.example\\@api.example.com/",
            "http://api.example.com/",
        ] {
            assert!(b.authorises_url(denied).is_err(), "{denied}");
        }
        assert!(bearer_binding("l", "localhost").authorises_url("http://localhost:9/").is_ok(), "loopback over http");
        assert!(bearer_binding("l", "127.0.0.1").authorises_url("http://127.0.0.1:9/").is_ok());
        b.allow_plaintext = true;
        assert!(b.authorises_url("http://api.example.com/").is_ok());
        b.path_prefix = Some("/v1".into());
        assert!(b.authorises_url("https://api.example.com/v1").is_ok());
        assert!(b.authorises_url("https://api.example.com/v1/x").is_ok());
        assert!(b.authorises_url("https://api.example.com/v10").is_err());
        assert!(b.authorises_url("https://api.example.com/v1/../admin").is_err(), "the normalised path");
        // An error names the binding and the host, never a value (there is none here to name).
        let e = bearer_binding("m", "api.example.com").authorises_url("https://other.example/").unwrap_err();
        assert!(e.contains("`m`") && e.contains("other.example"), "{e}");
    }

    /// Placeholders are found wherever a header value holds them.
    #[test]
    fn placeholders_are_found_in_a_header_value() {
        assert_eq!(credential_placeholders_in("Bearer mycelium-credential:openai"), vec!["openai"]);
        assert_eq!(credential_placeholders_in("a mycelium-credential:x.y_z-1 b mycelium-credential:q,"), vec!["x.y_z-1", "q"]);
        assert_eq!(credential_placeholders_in("mycelium-credential:"), vec![""]);
        assert!(credential_placeholders_in("Bearer sk-123").is_empty());
        assert_eq!(credential_placeholder("n"), "mycelium-credential:n");
    }

    /// TOML and env load the same bindings; `validate()` refuses each malformed shape by name.
    #[test]
    fn credential_bindings_load_from_toml_and_env_and_are_validated() {
        let cfg: GossipConfig = toml::from_str(
            "[[egress_credentials]]\nname = \"openai\"\nhost = \"api.openai.com\"\npath_prefix = \"/v1\"\nform = \"bearer\"\nvalue_file = \"/run/secrets/openai\"\n\n\
             [[egress_credentials]]\nname = \"anthropic\"\nhost = \"api.anthropic.com\"\nform = \"header\"\nheader = \"x-api-key\"\nvalue_env = \"ANTHROPIC_KEY\"\n",
        )
        .unwrap();
        cfg.validate().expect("valid");
        let from_env = parse_egress_credentials_env(
            "openai|api.openai.com/v1|bearer|file:/run/secrets/openai; anthropic|api.anthropic.com|header:x-api-key|env:ANTHROPIC_KEY",
        )
        .unwrap();
        assert_eq!(from_env, cfg.egress_credentials, "the two doors load the same bindings");
        let basic = parse_egress_credentials_env("reg|registry.local|basic:svc|env:REG_PW|plaintext").unwrap();
        assert_eq!((basic[0].form, basic[0].username.as_deref(), basic[0].allow_plaintext), (CredentialForm::Basic, Some("svc"), true));
        for bad in ["x|h|bearer", "x|h|token|env:V", "x|h|bearer|V", "x|h|bearer|env:V|yes"] {
            assert!(parse_egress_credentials_env(bad).is_err(), "{bad}");
        }

        let refused = |mutate: &dyn Fn(&mut GossipConfig), needle: &str| {
            let mut c = GossipConfig::default();
            c.egress_credentials = vec![bearer_binding("m", "api.example.com")];
            mutate(&mut c);
            let e = c.validate().unwrap_err().to_string();
            assert!(e.contains("egress_credentials") && e.contains(needle), "{needle}: {e}");
        };
        refused(&|c| c.egress_credentials.push(bearer_binding("m", "b.example")), "share the name");
        refused(&|c| c.egress_credentials[0].name = "a/b".into(), "binding name");
        refused(&|c| c.egress_credentials[0].host = "api.example.com:443".into(), "host");
        refused(&|c| c.egress_credentials[0].host = "https://api.example.com".into(), "host");
        refused(&|c| c.egress_credentials[0].host = ".example.com".into(), "host");
        refused(&|c| c.egress_credentials[0].path_prefix = Some("v1".into()), "path_prefix");
        refused(&|c| c.egress_credentials[0].value_file = Some("/f".into()), "not both");
        refused(&|c| c.egress_credentials[0].value_env = None, "value_env");
        refused(&|c| c.egress_credentials[0].form = CredentialForm::Header, "header");
        refused(&|c| c.egress_credentials[0].form = CredentialForm::Basic, "username");
        refused(&|c| c.egress_credentials[0].header = Some("x-k".into()), "not Bearer");
        refused(&|c| c.egress.allow_hosts = vec!["other.example".into()], "allow_hosts");
    }

    #[test]
    fn egress_host_of_url_parses_forms() {
        assert_eq!(host_of_url("http://h.example/p").as_deref(), Some("h.example"));
        assert_eq!(host_of_url("https://u:p@h.example:9000/p?x#y").as_deref(), Some("h.example"));
        assert_eq!(host_of_url("h.example:8080/p").as_deref(), Some("h.example"));
        assert_eq!(host_of_url("http://[::1]:8080/p").as_deref(), Some("::1"));
        // The WHATWG parser reads `http:///nohost` as host `nohost` — and so does the client, which
        // is the point (R4). Under a non-empty allow-list it is still refused unless listed.
        assert_eq!(host_of_url("http:///nohost").as_deref(), Some("nohost"));
        assert_eq!(host_of_url("http://"), None);
    }

    #[test]
    fn validate_rejects_empty_bind_address() {
        let mut cfg = GossipConfig::default();
        cfg.bind_address = String::new();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_zero_port() {
        let mut cfg = GossipConfig::default();
        cfg.bind_port = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_zero_ttl() {
        let mut cfg = GossipConfig::default();
        cfg.default_ttl = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_zero_swim_timing_when_detector_on() {
        // Audit 2026-07-15 pass 4: a zero swim_probe_interval_ms PANICS tokio::time::interval →
        // node-abort under panic=abort; validate() must reject it (SWIM is on by default).
        for setter in [
            |c: &mut GossipConfig| c.swim_probe_interval_ms = 0,
            |c: &mut GossipConfig| c.swim_probe_timeout_ms = 0,
            |c: &mut GossipConfig| c.swim_suspicion_timeout_ms = 0,
        ] {
            let mut cfg = GossipConfig::default();
            assert!(cfg.swim_failure_detector, "precondition: detector on by default");
            setter(&mut cfg);
            assert!(cfg.validate().is_err(), "zero SWIM timing must be rejected when the detector is on");
        }
        // Inert when the detector is off → accepted.
        let mut off = GossipConfig::default();
        off.swim_failure_detector = false;
        off.swim_probe_interval_ms = 0;
        assert!(off.validate().is_ok(), "a zero interval is inert when the detector is off");
    }

    /// **ER37 (R8-07): fewer than two SWIM gossip updates per message is refused, at every door.** With one, the
    /// sample's single slot goes to the recency half and the random half never runs (`gossip_sample`), so the long
    /// tail of the roster never re-disseminates; with zero, nothing but the sender's own state is carried. The doors:
    /// a value set in code (`validate()`, which `start()`'s preflight and `doctor` call), the config file and the
    /// `GOSSIP_SWIM_GOSSIP_UPDATES` override (both through `load_from_file`). Inert, and accepted, with the detector off.
    #[test]
    fn swim_gossip_updates_below_two_is_refused_at_every_door() {
        let refused = |r: Result<GossipConfig, GossipError>, door: &str| match r {
            Err(GossipError::InvalidField { field: "swim_gossip_updates", reason }) => {
                assert!(reason.contains("at least 2"), "{door}: the reason names the floor: {reason}");
            }
            other => panic!("{door}: expected a refusal naming swim_gossip_updates, got {other:?}"),
        };
        for n in [0usize, 1] {
            let mut cfg = GossipConfig::default();
            cfg.swim_gossip_updates = n;
            refused(cfg.validate().map(|_| GossipConfig::default()), &format!("code, {n}"));
        }
        let mut two = GossipConfig::default();
        two.swim_gossip_updates = 2;
        assert!(two.validate().is_ok(), "two is the floor: one recent and one random slot");
        let mut off = GossipConfig::default();
        off.swim_failure_detector = false;
        off.swim_gossip_updates = 0;
        assert!(off.validate().is_ok(), "inert when the detector is off");

        let _lock = env_test_lock();
        let var = "GOSSIP_SWIM_GOSSIP_UPDATES";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        let path = std::env::temp_dir().join(format!("mycelium-er37-swim-{}.toml", std::process::id()));
        let body = toml::to_string(&GossipConfig::default()).expect("the default serialises");
        let with = |n: usize| body.replace("swim_gossip_updates = 12", &format!("swim_gossip_updates = {n}"));
        assert!(with(1) != body, "precondition: the file carries the key");
        set_test_env(&_lock, var, None);
        std::fs::write(&path, with(1)).unwrap();
        refused(GossipConfig::load_from_file(&path), "file, 1");
        std::fs::write(&path, with(2)).unwrap();
        assert!(GossipConfig::load_from_file(&path).is_ok(), "file, 2");
        set_test_env(&_lock, var, Some("1"));
        refused(GossipConfig::load_from_file(&path), "env, 1");
        set_test_env(&_lock, var, Some("0"));
        refused(GossipConfig::load_from_file(&path), "env, 0");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn validate_rejects_zero_writer_channel_depth() {
        let mut cfg = GossipConfig::default();
        cfg.writer_channel_depth = 0;
        assert!(cfg.validate().is_err());
    }

    /// Identity-and-lifecycle I4: the `call:` mandate's settings refuse what cannot hold — a mint under the legacy
    /// profile (no envelope to carry it), a window of 0 or past `GRANT_TTL_CAP_SECS`, and a grant retention below the
    /// longest grant window (D-5's floor would be the setting's, not the window's). Seen failing first: with the three
    /// checks out of `validate()`, every case below was accepted.
    #[test]
    fn the_call_mandate_settings_refuse_what_cannot_hold() {
        let ok = GossipConfig::default();
        assert!(!ok.collect_expired_records, "nothing is collected until the operator turns it on (#794's review, K3)");
        assert!(!ok.gateway_mint_call_mandates && ok.call_mandate_ttl_secs == 300 && ok.max_drain_secs == 300 && ok.grant_retention_secs == 604_800);
        assert!(ok.validate().is_ok());
        let refused = |edit: &dyn Fn(&mut GossipConfig)| {
            let mut c = GossipConfig::default();
            edit(&mut c);
            match c.validate() {
                Err(GossipError::InvalidField { field, .. }) => field,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(refused(&|c| c.call_mandate_ttl_secs = 0), "call_mandate_ttl_secs");
        assert_eq!(refused(&|c| c.call_mandate_ttl_secs = GRANT_TTL_CAP_SECS + 1), "call_mandate_ttl_secs");
        assert_eq!(refused(&|c| c.grant_retention_secs = GRANT_TTL_CAP_SECS - 1), "grant_retention_secs");
        // §9 O17: a cancel's answer is bounded, never unbounded (0) and never past the default call window.
        assert_eq!(ok.cancel_answer_timeout_ms, 5_000, "the evidence journal's acknowledgement bound");
        assert_eq!(refused(&|c| c.cancel_answer_timeout_ms = 0), "cancel_answer_timeout_ms");
        assert_eq!((ok.wal_ack_timeout_ms, ok.gossip_room_timeout_ms), (5_000, 2_000));
        assert_eq!(ok.evidence_ack_timeout_ms, 5_000);
        assert_eq!(refused(&|c| c.evidence_ack_timeout_ms = 0), "evidence_ack_timeout_ms");
        assert_eq!(refused(&|c| c.evidence_ack_timeout_ms = LOCAL_WAIT_TIMEOUT_CAP_MS + 1), "evidence_ack_timeout_ms");
        assert_eq!(refused(&|c| c.wal_ack_timeout_ms = 0), "wal_ack_timeout_ms");
        assert_eq!(refused(&|c| c.wal_ack_timeout_ms = LOCAL_WAIT_TIMEOUT_CAP_MS + 1), "wal_ack_timeout_ms");
        assert_eq!(refused(&|c| c.gossip_room_timeout_ms = 0), "gossip_room_timeout_ms");
        assert_eq!(refused(&|c| c.gossip_room_timeout_ms = LOCAL_WAIT_TIMEOUT_CAP_MS + 1), "gossip_room_timeout_ms");
        assert_eq!(refused(&|c| c.cancel_answer_timeout_ms = CANCEL_ANSWER_TIMEOUT_CAP_MS + 1), "cancel_answer_timeout_ms");
        assert!(GossipConfig { cancel_answer_timeout_ms: CANCEL_ANSWER_TIMEOUT_CAP_MS, ..GossipConfig::default() }.validate().is_ok());
        let mut edge = GossipConfig { gateway_mint_call_mandates: true, call_mandate_ttl_secs: GRANT_TTL_CAP_SECS, grant_retention_secs: GRANT_TTL_CAP_SECS, ..GossipConfig::default() };
        assert!(edge.validate().is_ok());
        edge.max_drain_secs = 0;
        assert!(edge.validate().is_ok(), "no drain past the window is a choice, not a fault");
        // What a table forgets after a leap of the clock lasts two hours at most.
        assert_eq!(refused(&|c| c.max_drain_secs = 3_599), "max_drain_secs");
        assert!(GossipConfig { max_drain_secs: 3_598, max_clock_drift_ms: 1_800_000, ..GossipConfig::default() }.validate().is_ok());
        assert_eq!(refused(&|c| c.max_clock_drift_ms = 1_800_001), "max_clock_drift_ms");
        assert!(GossipConfig { max_clock_drift_ms: 0, ..GossipConfig::default() }.validate().is_ok());
    }

    #[test]
    fn validate_default_is_valid() {
        assert!(GossipConfig::default().validate().is_ok());
    }

    // ── WS-C M8: startup auto-derivation ─────────────────────────────────────

    #[test]
    fn integer_sqrt_is_floor_sqrt() {
        for n in [0usize, 1, 2, 3, 4, 8, 15, 16, 17, 99, 100, 101, 1000, 1_000_000] {
            let r = super::integer_sqrt(n);
            assert!(r * r <= n && (r + 1) * (r + 1) > n, "isqrt({n}) = {r}");
        }
    }

    /// G-C1: derived values match the documented formula table **and** the resolved
    /// config is valid + satisfies the soft tuning invariants, for a sweep of N.
    #[test]
    fn derive_matches_table_and_invariants() {
        // (N, ttl, writer_depth, seen, ping, propagation) — computed from the §4.2 table.
        let cases = [
            (1usize,    5u8, 1024usize, 100_000usize,   1usize, 60u64),
            (3,         5,   1024,      100_000,         3,      60),
            (20,        5,   1024,      100_000,        20,      60),
            (50,        6,   1024,      100_000,        20,      60),
            (100,       7,   1024,      100_000,        20,      60),
            (1000,     10,   4000,    1_000_000,        31,      60),
        ];
        for (n, ttl, wd, seen, ping, prop) in cases {
            let mut c = GossipConfig::auto();
            // auto() leaves the five formula fields at the 0 sentinel.
            assert_eq!(
                (c.default_ttl, c.writer_channel_depth, c.max_seen_entries,
                 c.ping_peer_sample_size, c.propagation_window_secs),
                (0, 0, 0, 0, 0), "auto() must zero the formula fields");
            c.derive_unset(n);
            assert_eq!(c.default_ttl, ttl, "default_ttl @ N={n}");
            assert_eq!(c.writer_channel_depth, wd, "writer_channel_depth @ N={n}");
            assert_eq!(c.max_seen_entries, seen, "max_seen_entries @ N={n}");
            assert_eq!(c.ping_peer_sample_size, ping, "ping_peer_sample_size @ N={n}");
            assert_eq!(c.propagation_window_secs, prop, "propagation_window_secs @ N={n}");
            // The resolved config must pass validate() (no field left at the 0 sentinel).
            assert!(c.validate().is_ok(), "derived config must validate @ N={n}");
            // Soft invariants on the resolved config (defaults: health=10, evict=3, backoff=5).
            assert!(c.reconnect_backoff_secs + 2 < c.health_check_interval_secs, "invariant 1 @ N={n}");
            assert!(c.propagation_window_secs >= c.health_check_interval_secs * c.peer_eviction_intervals,
                "invariant 3 @ N={n}");
            // default_ttl must cover the gossip diameter ⌈log2(N+1)⌉ (invariant 4).
            let ceil_log2 = if n == 0 { 0 } else { (usize::BITS - n.leading_zeros()) as usize };
            assert!(c.default_ttl as usize >= ceil_log2.min(u8::MAX as usize) || c.default_ttl == 5,
                "invariant 4 @ N={n}");
        }
    }

    /// G-C1 edge: derivation is idempotent and `derive_unset` is a no-op once filled.
    #[test]
    fn derive_is_idempotent() {
        let mut c = GossipConfig::auto();
        c.derive_unset(100);
        let once = c.clone();
        c.derive_unset(100);
        assert_eq!(c, once, "second derive_unset must be a no-op");
        // And deriving on the static Default (no 0 sentinels) changes nothing.
        let mut d = GossipConfig::default();
        let before = d.clone();
        d.derive_unset(9999);
        assert_eq!(d, before, "derive must not touch explicitly-set (non-zero) fields");
    }

    /// G-C3: explicit operator values always win over derivation, regardless of N.
    #[test]
    fn explicit_values_override_derivation() {
        let mut c = GossipConfig {
            default_ttl:             9,
            writer_channel_depth:    7777,
            max_seen_entries:        222_222,
            ping_peer_sample_size:   33,
            propagation_window_secs: 4242,
            ..GossipConfig::default()
        };
        c.derive_unset(1_000_000); // large N would otherwise raise every field
        assert_eq!(c.default_ttl, 9);
        assert_eq!(c.writer_channel_depth, 7777);
        assert_eq!(c.max_seen_entries, 222_222);
        assert_eq!(c.ping_peer_sample_size, 33);
        assert_eq!(c.propagation_window_secs, 4242);
    }

    /// G-C3 (detection-not-prevention): an explicit config that violates a soft invariant
    /// is **honoured** (validate passes) — `audit_invariants` only warns, never rejects.
    #[test]
    fn invariant_violating_explicit_config_is_honoured() {
        let c = GossipConfig {
            // propagation (60) < eviction window (40 × 3 = 120) — trips invariant 3.
            health_check_interval_secs: 40,
            peer_eviction_intervals:    3,
            propagation_window_secs:    60,
            // backoff (39) ≥ health − 2 (38) — trips invariant 1.
            reconnect_backoff_secs:     39,
            ..GossipConfig::default()
        };
        c.audit_invariants(); // emits warns; must not panic
        assert!(c.validate().is_ok(), "soft-invariant violations are warned, not rejected");
    }

    #[test]
    fn validate_rejects_zero_gossip_channel_capacity() {
        let mut cfg = GossipConfig::default();
        cfg.gossip_channel_capacity = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_zero_max_seen_entries() {
        let mut cfg = GossipConfig::default();
        cfg.max_seen_entries = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_zero_peer_eviction_intervals() {
        let mut cfg = GossipConfig::default();
        cfg.peer_eviction_intervals = 0;
        assert!(cfg.validate().is_err());
    }

    /// Y2's replay (2026-10-28, found by CI): the default shard count read the host's CPU count, so a recording made on
    /// a 12-core machine (16 shards) diverged at its first sharded send replayed on a 4-core runner (4 shards). Under
    /// `sim` the default is the same on every host.
    #[cfg(feature = "sim")]
    #[test]
    fn under_sim_the_default_shard_count_does_not_read_the_host() {
        assert_eq!(GossipConfig::default().gossip_shards, SIM_GOSSIP_SHARDS, "a recording's shard map would follow the machine it was made on");
    }

    /// **A consent principal holds `grant:issue` or nothing** (identity-and-lifecycle I7, A; exit 14): `validate()`
    /// refuses any other scope by name — `*`, a family wildcard, another exact scope, `grant:relay` — and a blank or
    /// repeated name; `grant:issue` and an empty list pass, and the table parses from TOML with unknown keys refused
    /// (a `token` there would be a bearer for a person who only decides). Each entry names the one consent grade
    /// accepted for it (`signed_with`), required and refused when absent or not a consent grade. Seen failing first
    /// with the scope check removed (`*` and `kv:read` were accepted), with the name check reduced to blank-only, and
    /// with the grade check removed (an entry with no grade, and one naming `service`, were accepted).
    #[test]
    fn a_consent_principal_holds_grant_issue_or_nothing() {
        let entry = |name: &str, scopes: &[&str]| GatewayConsentPrincipal { name: name.into(), scopes: scopes.iter().map(|s| s.to_string()).collect(), signed_with: "tty".into() };
        let mut cfg = GossipConfig::default();
        cfg.gateway_consent_principals = vec![entry("richard", &["grant:issue"]), entry("dana", &[])];
        cfg.validate().expect("grant:issue, or nothing");
        for bad in ["*", "grant:*", "grant:relay", "kv:read", "identity:write", "mcp:invoke", ""] {
            cfg.gateway_consent_principals = vec![entry("richard", &["grant:issue", bad])];
            let err = cfg.validate().expect_err(bad);
            assert!(matches!(&err, GossipError::InvalidField { field: "gateway_consent_principals", reason } if reason.contains(&format!("{bad:?}")) && reason.contains("richard")), "{bad}: {err}");
        }
        // A name no consent certificate can carry (#810's review): blank, padded, two segments, outside the
        // alphabet, a dot segment, a reserved client name, too long.
        for bad in ["", "  ", " richard", "richard ", "fleet/richard", "rich ard", "richárd", ".", "..", "legacy", &"a".repeat(129)] {
            cfg.gateway_consent_principals = vec![entry(bad, &["grant:issue"])];
            let err = cfg.validate().expect_err(bad);
            assert!(matches!(&err, GossipError::InvalidField { field: "gateway_consent_principals", reason } if reason.contains("no consent certificate can carry")), "NAME {bad:?}: {err}");
        }
        for good in ["richard", "r.t-1_x", &"a".repeat(128)] {
            cfg.gateway_consent_principals = vec![entry(good, &["grant:issue"])];
            cfg.validate().unwrap_or_else(|e| panic!("{good}: {e}"));
        }
        cfg.gateway_consent_principals = vec![entry("richard", &["grant:issue"]), entry("richard", &[])];
        assert!(matches!(cfg.validate(), Err(GossipError::InvalidField { field: "gateway_consent_principals", .. })), "a repeated name");
        let parsed: GossipConfig = toml::from_str("[[gateway_consent_principals]]\nname = \"richard\"\nscopes = [\"grant:issue\"]\nsigned_with = \"tty\"\n").unwrap();
        assert_eq!(parsed.gateway_consent_principals, vec![entry("richard", &["grant:issue"])]);
        assert_eq!(GatewayConsentPrincipal::new("richard", "tty"), entry("richard", &["grant:issue"]));
        // The grade is required and is a consent grade (the maintainer's decision of 2026-11-17): every consent
        // grade passes; none, `service`, a near miss and a list's worth do not — by name.
        for grade in crate::tls::ConsentGrade::ALL {
            cfg.gateway_consent_principals = vec![GatewayConsentPrincipal::new("richard", grade.as_str())];
            cfg.validate().unwrap_or_else(|e| panic!("{grade}: {e}"));
        }
        for bad in ["", "service", "ttty", "TTY", "os_presence", "tty,recording"] {
            cfg.gateway_consent_principals = vec![GatewayConsentPrincipal::new("richard", bad)];
            let err = cfg.validate().expect_err(bad);
            assert!(matches!(&err, GossipError::InvalidField { field: "gateway_consent_principals", reason } if reason.contains("richard") && (reason.contains("names no grade") || reason.contains("not a consent grade"))), "GRADE {bad:?}: {err}");
        }
        let ungraded: GossipConfig = toml::from_str("[[gateway_consent_principals]]\nname = \"richard\"\nscopes = [\"grant:issue\"]\n").unwrap();
        assert!(matches!(ungraded.validate(), Err(GossipError::InvalidField { field: "gateway_consent_principals", reason }) if reason.contains("names no grade")), "a file's entry without signed_with");
        assert!(toml::from_str::<GossipConfig>("[[gateway_consent_principals]]\nname = \"richard\"\ntoken = \"s\"\n").is_err(), "a bearer on a consent principal");
        assert!(GossipConfig::default().gateway_consent_principals.is_empty(), "default: no consent principal decides");
    }

    #[test]
    fn validate_rejects_zero_gossip_shards() {
        let mut cfg = GossipConfig::default();
        cfg.gossip_shards = 0;
        assert!(cfg.validate().is_err());
    }

    // ── the enforced domain profile (item 2 PR 1) ────────────────────────────────────────────
    //
    // The profile is a *refusal*, so each test below is the refusal happening — and the last two
    // are the ones that matter: a check that only ever rejects is as useless as one that only ever
    // accepts, so `Open` must be untouched and a correct `Enforced` config must pass.

    /// SWIM off is the point of the profile, not a nicety: its control datagrams are
    /// unauthenticated UDP, and that is exactly what must not run at a federation boundary.
    // ── doc-coverage run 17: the gaps closed by making settings of what was hardcoded ──

    #[test]
    fn named_tokens_parse_from_the_environment_format() {
        let toks = parse_named_tokens_env("ci-bot|s3cr3t|mcp:invoke, mesh:serve ; skill-server|t0k3n|mesh:serve").unwrap();
        assert_eq!(toks.len(), 2);
        assert_eq!((toks[0].name.as_str(), toks[0].token.as_str()), ("ci-bot", "s3cr3t"));
        assert_eq!(toks[0].scopes, vec!["mcp:invoke".to_string(), "mesh:serve".to_string()]);
        assert_eq!(toks[1].scopes, vec!["mesh:serve".to_string()]);
        assert!(parse_named_tokens_env("").unwrap().is_empty(), "empty is no tokens, not an error");
    }

    #[test]
    fn a_malformed_named_token_entry_refuses_the_whole_variable() {
        for bad in ["ci-bot|s3cr3t", "|s3cr3t|kv:read", "ci-bot||kv:read", "ci-bot|s3cr3t|"] {
            let err = parse_named_tokens_env(bad).expect_err(bad);
            assert!(format!("{err}").contains("gateway_named_tokens"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_family_wildcard_scope_is_refused_at_validate_not_silently_inert() {
        let mut cfg = GossipConfig::default();
        cfg.gateway_named_tokens = vec![GatewayNamedToken {
            name: "llm-client".into(), token: "t".into(), scopes: vec!["llm:*".into()],
        }];
        let err = cfg.validate().expect_err("`llm:*` admits nothing and must be refused by name");
        assert!(format!("{err}").contains("llm:*"), "{err}");
        cfg.gateway_named_tokens[0].scopes = vec!["*".into()];
        cfg.validate().expect("the single wildcard is the one wildcard");
    }

    #[test]
    fn a_zero_confidence_bound_is_refused() {
        let mut cfg = GossipConfig::default();
        assert_eq!((cfg.control_max_staleness_ms, cfg.control_min_peers_heard), (30_000, 1));
        cfg.control_max_staleness_ms = 0;
        assert!(format!("{}", cfg.validate().unwrap_err()).contains("control_max_staleness_ms"));
        cfg.control_max_staleness_ms = 30_000;
        cfg.control_min_peers_heard = 0;
        assert!(format!("{}", cfg.validate().unwrap_err()).contains("control_min_peers_heard"));
    }

    /// **A setting this release removed is refused by name, from the file and from the environment** (3.0.0,
    /// `deprecations.md` §262), at every value: the one that asked for what the node now always does as well as the
    /// one that opted out. An unknown key is only warned about (§221), which would let a node that opted out start and
    /// vote the other way with one log line. The controls: a misspelt key and an unrelated newer one are still warned
    /// about, and a file that names neither loads. `kv_require_signed_frames` (§260) the same, and its refusal says what refuses
    /// unsigned writes: with `true` and no `[tls]` an operator believed they were checked. Seen failing first for each with the removal
    /// alone: the file loaded, the key listed as unknown.
    #[test]
    fn a_removed_setting_is_refused_by_name_from_the_file_and_from_the_environment() {
        let _lock = env_test_lock();
        let settings = [
            ("consensus_votes_to_proposer", "GOSSIP_CONSENSUS_VOTES_TO_PROPOSER", "there is no opt-out"),
            ("kv_require_signed_frames", "GOSSIP_KV_REQUIRE_SIGNED_FRAMES", "With [tls] a node refuses every unsigned write that is gossiped to it, and without [tls] none"),
        ];
        let _guards = settings.map(|(_, var, _)| {
            let guard = EnvGuard(&_lock, var, std::env::var(var).ok());
            set_test_env(&_lock, var, None);
            guard
        });
        for (key, var, says) in settings {
            for text in [format!("{key} = false\n"), format!("bind_port = 7946\n{key} = true\n")] {
                let e = GossipConfig::parse_file_text(&text).map(|(_, unknown)| unknown).expect_err("a removed key was not refused").to_string();
                assert!(e.contains(&format!("'{key}'")) && e.contains("removed in 3.0.0") && e.contains(says), "{e}");
            }
            for v in ["false", "true", "0", ""] {
                set_test_env(&_lock, var, Some(v));
                let e = GossipConfig::default().apply_env_overrides().expect_err("a removed variable was not refused").to_string();
                assert!(e.contains(&format!("`{var}`")) && e.contains("removed in 3.0.0") && e.contains(says), "{v:?}: {e}");
                assert_eq!(GossipConfig::unknown_env_vars_in([var]), Vec::<String>::new(), "refused, so not also listed as ignored");
            }
            set_test_env(&_lock, var, None);
        }
        GossipConfig::default().apply_env_overrides().expect("unset, nothing is refused");
        let e = GossipConfig::parse_file_text("gateway_accept_unnamed_decisions = true\n").map(|_| ()).expect_err("a removed key was not refused").to_string();
        assert!(e.contains("decision_names_nothing") && e.contains("no opt-out"), "{e}");
        GossipConfig::parse_file_text("gateway_accept_unnamed_decisions = false\n").expect("what every node does");
        let (_, unknown) = GossipConfig::parse_file_text("consensus_votes_to_propose = false\nlater_key = 1\n").expect("a misspelt key is not refused");
        assert_eq!(unknown, ["consensus_votes_to_propose", "later_key"]);
    }

    /// **An empty configuration file is `GossipConfig::default()`, field for field** (#1003's review, finding 5). The
    /// struct's `#[serde(default)]` fills every missing key from `GossipConfig::default()`; a field-level
    /// `#[serde(default)]` would fill its key from the field type's own default instead, so a field whose `Default`
    /// value differs from its type's (a `bool` that defaults to `true`, as `require_identity_proofs` does) would read differently from a file that never names it. This holds every field at once, including the
    /// ones whose default flips later.
    #[test]
    fn an_empty_configuration_file_is_the_default_configuration() {
        let parsed: GossipConfig = toml::from_str("").expect("an empty file parses");
        assert_eq!(parsed, GossipConfig::default());
    }

    /// The three new variables are applied, and a malformed named-token entry refuses the
    /// override rather than silently leaving the table empty.
    #[test]
    fn the_control_bound_and_named_tokens_come_from_the_environment() {
        let _lock = env_test_lock();
        let vars = ["GOSSIP_CONTROL_MAX_STALENESS_MS", "GOSSIP_CONTROL_MIN_PEERS_HEARD", "GOSSIP_GATEWAY_NAMED_TOKENS"];
        let _guards: Vec<EnvGuard> = vars.iter().map(|v| EnvGuard(&_lock, v, std::env::var(v).ok())).collect();
        set_test_env(&_lock, vars[0], Some("90000"));
        set_test_env(&_lock, vars[1], Some("3"));
        set_test_env(&_lock, vars[2], Some("ci-bot|s3cr3t|mcp:invoke;skill-server|t0k3n|mesh:serve"));
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides().expect("well-formed overrides apply");
        assert_eq!((cfg.control_max_staleness_ms, cfg.control_min_peers_heard), (90_000, 3));
        assert_eq!(cfg.gateway_named_tokens.len(), 2);
        assert_eq!(cfg.gateway_named_tokens[1].scopes, vec!["mesh:serve".to_string()]);

        set_test_env(&_lock, vars[2], Some("ci-bot|s3cr3t"));
        let err = GossipConfig::default().apply_env_overrides().expect_err("a malformed entry refuses");
        assert!(format!("{err}").contains("gateway_named_tokens"), "{err}");
    }

    /// Post-360 plan row L: `GOSSIP_EGRESS_CREDENTIALS` replaces the TOML's bindings, and a malformed
    /// entry refuses the override by name.
    #[test]
    fn egress_credentials_come_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_EGRESS_CREDENTIALS";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        set_test_env(&_lock, var, Some("openai|api.openai.com/v1|bearer|file:/run/secrets/openai"));
        let mut cfg = GossipConfig::default();
        cfg.egress_credentials = vec![bearer_binding("from-toml", "toml.example")];
        cfg.apply_env_overrides().expect("a well-formed binding applies");
        assert_eq!(cfg.egress_credentials.len(), 1);
        assert_eq!((cfg.egress_credentials[0].name.as_str(), cfg.egress_credentials[0].path_prefix.as_deref()), ("openai", Some("/v1")));
        set_test_env(&_lock, var, Some("openai|api.openai.com|bearer"));
        let err = GossipConfig::default().apply_env_overrides().expect_err("a malformed entry refuses");
        assert!(format!("{err}").contains("egress_credentials"), "{err}");
    }

    /// **One rule for blank secrets** (#598's adversarial review, finding 1). A blank token — empty or
    /// whitespace-only — in any credential form is refused by name at `validate()`. The env parser
    /// already refused a blank named token; a TOML table did not, so `[[gateway_scoped_tokens]] token
    /// = ""` with `scopes = ["*"]` counted as a credential at start and granted `*` to an empty bearer
    /// wherever the transport delivers one (HTTP/2 does not trim it).
    #[test]
    fn a_blank_gateway_token_is_refused_in_every_form() {
        let cases = [
            ("gateway_scoped_tokens", "[[gateway_scoped_tokens]]\ntoken = \"\"\nscopes = [\"*\"]\n"),
            ("gateway_named_tokens", "[[gateway_named_tokens]]\nname = \"ops\"\ntoken = \"   \"\nscopes = [\"*\"]\n"),
            ("gateway_auth_token", "gateway_auth_token = \"\"\n"),
            ("gateway_auth_token", "gateway_auth_token = \" \\t\"\n"),
        ];
        for (field, text) in cases {
            let cfg: GossipConfig = toml::from_str(text).expect("parses");
            match cfg.validate() {
                Err(GossipError::InvalidField { field: f, reason }) => {
                    assert_eq!(f, field, "{text}");
                    assert!(reason.contains("blank"), "{reason}");
                }
                other => panic!("a blank token in {field} must refuse at validate(), got {other:?}"),
            }
        }
        let ok: GossipConfig = toml::from_str("gateway_auth_token = \"s3cret\"\n[[gateway_scoped_tokens]]\ntoken = \"t\"\nscopes = [\"*\"]\n").unwrap();
        assert!(ok.validate().is_ok());
    }

    /// The insecure opt-in (plan P1) is a strict boolean from the environment: it waives a security
    /// refusal, so a typo is refused by name rather than read as either answer.
    #[test]
    fn the_unauthenticated_gateway_opt_in_parses_strictly_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_GATEWAY_ALLOW_UNAUTHENTICATED";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        assert!(!GossipConfig::default().gateway_allow_unauthenticated, "off by default");
        for (v, want) in [("1", true), ("true", true), ("yes", true), ("0", false), ("false", false), ("no", false)] {
            set_test_env(&_lock, var, Some(v));
            let mut cfg = GossipConfig::default();
            cfg.apply_env_overrides().expect("a boolean applies");
            assert_eq!(cfg.gateway_allow_unauthenticated, want, "{v}");
        }
        set_test_env(&_lock, var, Some("ture"));
        let err = GossipConfig::default().apply_env_overrides().expect_err("a typo refuses");
        assert!(matches!(err, GossipError::InvalidField { field: "gateway_allow_unauthenticated", .. }), "{err}");
    }

    /// The plaintext mesh's opt-in is a strict boolean from the environment, as the open gateway's is: it waives a
    /// security refusal.
    #[test]
    fn the_plaintext_mesh_opt_in_parses_strictly_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_ALLOW_PLAINTEXT_MESH";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        assert!(!GossipConfig::default().allow_plaintext_mesh, "off by default");
        for (v, want) in [("1", true), ("true", true), ("yes", true), ("0", false), ("false", false), ("no", false)] {
            set_test_env(&_lock, var, Some(v));
            let mut cfg = GossipConfig::default();
            cfg.apply_env_overrides().expect("a boolean applies");
            assert_eq!(cfg.allow_plaintext_mesh, want, "{v}");
        }
        for bad in ["ture", ""] {
            set_test_env(&_lock, var, Some(bad));
            let err = GossipConfig::default().apply_env_overrides().expect_err("a typo refuses");
            assert!(matches!(err, GossipError::InvalidField { field: "allow_plaintext_mesh", .. }), "{err}");
        }
    }

    /// Each `GOSSIP_TLS_*` path sets its own field of `[tls]`, turns TLS on where nothing else did, and leaves what a file
    /// said about the other fields. A blank one is refused, and takes no TLS away.
    #[test]
    fn each_tls_path_from_the_environment_sets_its_own_field_and_turns_tls_on() {
        type Get = fn(&TlsConfig) -> Option<PathBuf>;
        let _lock = env_test_lock();
        let paths: [(&str, Get); 4] = [
            ("GOSSIP_TLS_AUTO_CERT_DIR", |t| Some(t.auto_cert_dir.clone())),
            ("GOSSIP_TLS_CA_CERT_PEM", |t| t.ca_cert_pem.clone()),
            ("GOSSIP_TLS_CERT_PEM", |t| t.cert_pem.clone()),
            ("GOSSIP_TLS_KEY_PEM", |t| t.key_pem.clone()),
        ];
        let file = TlsConfig {
            cert_pem:      Some("file/cert".into()),
            key_pem:       Some("file/key".into()),
            ca_cert_pem:   Some("file/ca".into()),
            auto_cert_dir: "file/dir".into(),
        };
        for (i, (var, _)) in paths.iter().enumerate() {
            let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
            for from_file in [None, Some(file.clone())] {
                set_test_env(&_lock, var, Some("env/path"));
                let mut cfg = GossipConfig { tls: from_file.clone(), ..GossipConfig::default() };
                cfg.apply_env_overrides().expect("a path applies");
                let (got, before) = (cfg.tls.expect("TLS is on"), from_file.clone().unwrap_or_default());
                for (j, (name, get)) in paths.iter().enumerate() {
                    let want = if i == j { Some(PathBuf::from("env/path")) } else { get(&before) };
                    assert_eq!(get(&got), want, "{var} set, {name} read, a file's [tls]: {}", from_file.is_some());
                }
                set_test_env(&_lock, var, Some(" "));
                let mut cfg = GossipConfig { tls: from_file.clone(), ..GossipConfig::default() };
                let err = cfg.apply_env_overrides().expect_err("a blank path refuses").to_string();
                assert!(err.contains(var), "the refusal names the variable: {err}");
                assert_eq!(cfg.tls, from_file, "nothing is taken away");
            }
        }
    }

    /// The A2A switch is off by default, a strict boolean from the environment (it opens a surface an
    /// anonymous caller reaches), and refused by `validate()` with no gateway to serve it on.
    #[test]
    fn the_a2a_switch_is_off_by_default_strict_from_the_environment_and_needs_a_gateway() {
        let _lock = env_test_lock();
        let var = "GOSSIP_GATEWAY_A2A";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        assert!(!GossipConfig::default().gateway_a2a, "off by default");
        for (v, want) in [("1", true), ("true", true), ("yes", true), ("0", false), ("false", false), ("no", false)] {
            set_test_env(&_lock, var, Some(v));
            let mut cfg = GossipConfig::default();
            cfg.apply_env_overrides().expect("a boolean applies");
            assert_eq!(cfg.gateway_a2a, want, "{v}");
        }
        set_test_env(&_lock, var, Some("on"));
        let err = GossipConfig::default().apply_env_overrides().expect_err("a typo refuses");
        assert!(matches!(err, GossipError::InvalidField { field: "gateway_a2a", .. }), "{err}");
        let mut cfg = GossipConfig { gateway_a2a: true, ..GossipConfig::default() };
        let err = cfg.validate().expect_err("no gateway, nothing to serve /a2a on");
        assert!(matches!(err, GossipError::InvalidField { field: "gateway_a2a", .. }), "{err}");
        cfg.http_port = Some(9051);
        cfg.validate().expect("with a gateway it validates");
        let parsed: GossipConfig = toml::from_str("http_port = 9051\ngateway_a2a = true\n").expect("parses");
        assert!(parsed.gateway_a2a, "the TOML key is the field's name");
    }

    /// The A2A default skill is unset by default, read from the environment trimmed, and a blank
    /// value is refused rather than read as unset (a typo must not quietly leave a stock client refused).
    /// Its shape and the switch it needs are `start()`'s to refuse (`preflight`, src/lib_tests.rs).
    #[test]
    fn the_a2a_default_skill_is_unset_by_default_and_strict_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_GATEWAY_A2A_DEFAULT_SKILL";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        set_test_env(&_lock, var, None);
        assert_eq!(GossipConfig::default().gateway_a2a_default_skill, None, "unset by default");
        set_test_env(&_lock, var, Some(" depot/dispatch "));
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides().expect("a skill name applies");
        assert_eq!(cfg.gateway_a2a_default_skill.as_deref(), Some("depot/dispatch"), "trimmed");
        for blank in ["", "   "] {
            set_test_env(&_lock, var, Some(blank));
            let err = GossipConfig::default().apply_env_overrides().expect_err("a blank refuses");
            assert!(matches!(err, GossipError::InvalidField { field: "gateway_a2a_default_skill", .. }), "{err}");
        }
        let parsed: GossipConfig =
            toml::from_str("http_port = 9051\ngateway_a2a = true\ngateway_a2a_default_skill = \"depot/dispatch\"\n")
                .expect("parses");
        assert_eq!(parsed.gateway_a2a_default_skill.as_deref(), Some("depot/dispatch"), "the TOML key is the field's name");
    }

    /// Y3 (D28): cross-origin reads are off by default, set from the environment as a list, and an
    /// entry a browser could never send — or one that would admit every page — is refused by name.
    #[test]
    fn cors_origins_are_off_by_default_and_parse_from_the_environment() {
        let _lock = env_test_lock();
        let var = "GOSSIP_GATEWAY_CORS_ORIGINS";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        assert!(GossipConfig::default().gateway_cors_origins.is_empty(), "off by default");
        set_test_env(&_lock, var, Some(" http://127.0.0.1:8099 , https://ops.example ,"));
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides().expect("a list applies");
        assert_eq!(cfg.gateway_cors_origins, vec!["http://127.0.0.1:8099", "https://ops.example"]);
        set_test_env(&_lock, var, Some("  "));
        let mut cfg = GossipConfig::default();
        cfg.gateway_cors_origins = vec!["http://x".into()];
        cfg.apply_env_overrides().expect("blank applies");
        assert!(cfg.gateway_cors_origins.is_empty(), "a blank variable means none");
    }

    #[test]
    fn a_cors_origin_is_an_exact_origin_or_it_is_refused_by_name() {
        for ok in ["http://127.0.0.1:8099", "https://ops.example", "http://[::1]:8099", "http://localhost", "https://a.b:8443",
                   "http://xn--bcher-kva.example", "http://[::ffff:7f00:1]", "http://[2001:db8::1:0:0:1]", "http://[1::]"] {
            assert_eq!(check_cors_origin(ok), Ok(()), "{ok}");
        }
        for (o, local) in [("http://127.0.0.1:8099", true), ("http://127.9.9.9", true), ("http://[::1]:8099", true),
                           ("http://localhost:8099", true), ("http://ops.localhost", true), ("https://ops.example", false),
                           ("http://10.0.0.1:8099", false), ("http://localhost.example", false)] {
            assert_eq!(cors_origin_is_loopback(o), local, "{o}");
        }
        for bad in [
            "*", "null", "NULL", "127.0.0.1:8099", "ftp://x", "HTTP://x", "http://", "http://x/", "http://x/path",
            "http://x?q", "http://x#f", "http://u@x", "http://*.example", "http://X.example", "http://::1",
            "http://[::1", "http://[::1]x", "http://x:0", "http://x:65536", "http://x:port", "http://x:80",
            "https://x:443", "http://x :1", "http://x:+8099", "http://x:08099", "http://x:", "http://bücher.example",
            "http://[0:0:0:0:0:0:0:1]:8099", "http://[::FFFF:127.0.0.1]", "http://[::ffff:127.0.0.1]",
            "http://[2001:db8:0:0:1::1]", "http://[2001:0db8::1]", "http://127.1:8099", "http://127.000.0.1",
            "http://010.0.0.1", "http://a,http://b", "http://a!b",
        ] {
            assert!(check_cors_origin(bad).is_err(), "{bad} must be refused");
        }
        let mut cfg = GossipConfig { http_port: Some(9050), ..GossipConfig::default() };
        cfg.gateway_cors_origins = vec!["http://127.0.0.1:8099".into(), "*".into()];
        let err = cfg.validate().expect_err("a wildcard is refused");
        assert!(matches!(err, GossipError::InvalidField { field: "gateway_cors_origins", .. }), "{err}");
        cfg.gateway_cors_origins = vec!["http://127.0.0.1:8099".into()];
        cfg.validate().expect("an exact origin is accepted");
        cfg.http_port = None;
        let err = cfg.validate().expect_err("no gateway, nothing to answer");
        assert!(matches!(err, GossipError::InvalidField { field: "gateway_cors_origins", .. }), "{err}");
    }

    #[test]
    fn the_enforced_domain_profile_refuses_swim() {
        let mut cfg = GossipConfig {
            domain_profile: DomainProfile::Enforced,
            tls: Some(TlsConfig::default()),
            ..Default::default()
        };
        cfg.swim_failure_detector = true;
        let err = cfg.validate().expect_err("SWIM on must be refused under the enforced profile");
        assert!(
            format!("{err}").contains("swim_failure_detector"),
            "the refusal must name the field that caused it: {err}"
        );
    }

    /// Admission *is* the domain. Without TLS there is no per-node CA root, so "independently
    /// admitted" has no mechanism behind it and the profile would be a label.
    #[test]
    fn the_enforced_domain_profile_refuses_a_missing_ca_root() {
        // SWIM defaults to ON, so it must be turned off here or the profile refuses on SWIM first
        // and this test would pass without ever exercising the TLS check. (Found by writing it:
        // the first version asserted on the wrong field's message.)
        let mut cfg = GossipConfig {
            domain_profile: DomainProfile::Enforced,
            tls: None,
            ..Default::default()
        };
        cfg.swim_failure_detector = false;
        let err = cfg.validate().expect_err("no TLS must be refused under the enforced profile");
        assert!(format!("{err}").contains("tls"), "the refusal must name the field: {err}");
    }

    /// A correctly configured domain member validates — otherwise the profile would be
    /// unreachable, which is a refusal that rejects everything.
    #[test]
    fn a_correctly_configured_domain_member_validates() {
        let mut cfg = GossipConfig {
            domain_profile: DomainProfile::Enforced,
            tls: Some(TlsConfig::default()),
            ..Default::default()
        };
        cfg.swim_failure_detector = false;
        cfg.validate().expect("TLS on, SWIM off is exactly what the profile asks for");
    }

    /// **Every existing configuration keeps working.** The default profile is `Open`, and nothing
    /// the enforced profile requires is required of anyone who has not asked for it.
    #[test]
    fn the_open_profile_is_the_default_and_requires_nothing_new() {
        let cfg = GossipConfig::default();
        assert_eq!(cfg.domain_profile, DomainProfile::Open, "default must not change behaviour");

        let mut swim_on_no_tls = GossipConfig::default();
        swim_on_no_tls.swim_failure_detector = true;
        swim_on_no_tls.tls = None;
        swim_on_no_tls
            .validate()
            .expect("a config the enforced profile would refuse must still be valid when Open");
    }

    #[test]
    fn domain_profile_parses_and_rejects_nonsense() {
        assert_eq!("open".parse::<DomainProfile>().unwrap(), DomainProfile::Open);
        assert_eq!("  Enforced ".parse::<DomainProfile>().unwrap(), DomainProfile::Enforced);
        let err = "strict".parse::<DomainProfile>().expect_err("not a profile");
        assert!(err.contains("'open' or 'enforced'"), "the error must say what is accepted: {err}");
    }

    #[test]
    fn roundtrip_toml() {
        let mut original = GossipConfig::default();
        original.bind_port = 9100;
        original.bind_address = "0.0.0.0".to_string();
        original.default_ttl = 7;
        original.health_check_interval_secs = 3;
        original.bootstrap_peers = vec![
            NodeId::new("127.0.0.1", 9101).unwrap(),
            NodeId::new("127.0.0.1", 9102).unwrap(),
        ];
        let toml_str = toml::to_string(&original).expect("serialise to TOML");
        let roundtripped: GossipConfig = toml::from_str(&toml_str).expect("deserialise from TOML");
        assert_eq!(roundtripped, original, "all fields must survive a TOML round-trip");
    }

    /// **An unknown key in the node configuration is named, with its dotted path** (`deprecations.md` §221). A misspelt
    /// top-level key, a misspelt key in a table, one in a map entry's table (`topology_policies.<group>`, which §219
    /// left loading as the default) and one in an array of tables are each returned — by the pure function, and by
    /// `parse_file_text`, which logs them. Seen failing first with `unknown_keys` returning nothing (the old silence).
    #[test]
    fn unknown_node_config_keys_are_named_with_their_dotted_paths() {
        let text = "bind_port = 7000\n\
                    swim_probe_intervall_ms = 500\n\
                    [persistence]\nbase_path = \"/var/lib/mycelium\"\nsnapshot_intervall_secs = 60\n\
                    [topology_policies.eu]\nspread_min_distnct = 2\n\
                    [[egress_credentials]]\nname = \"k\"\nhost = \"api.example.org\"\nform = \"bearer\"\nvalue_env = \"K\"\nvalue_enw = \"K\"\n";
        let (parsed, unknown) = GossipConfig::parse_file_text(text).expect("an unknown key does not refuse the load");
        let want = [
            "swim_probe_intervall_ms",
            "persistence.snapshot_intervall_secs",
            "topology_policies.eu.spread_min_distnct",
            "egress_credentials[0].value_enw",
        ];
        let mut got = unknown.clone();
        got.sort();
        let mut sorted = want.to_vec();
        sorted.sort();
        assert_eq!(got, sorted, "each unknown key, dotted");
        assert_eq!(GossipConfig::unknown_keys(text, &parsed), unknown, "the pure function and the loader agree");
        assert_eq!(parsed.bind_port, 7000, "the known keys still load");
        assert_eq!(parsed.topology_policies["eu"], GroupTopologyPolicy::default(), "the misspelt policy key reads as the default");
    }

    /// A test-only `Deserializer` that records, for each struct `Deserialize` reaches, the field names serde's derive passes
    /// to `deserialize_struct` (the type's `FIELDS`) at its path in the file — so the field list comes from the
    /// **deserialize side**, not from what serialises back (#981's review, round 2). It feeds each field a placeholder
    /// value and recurses: an `Option` is `Some`, a sequence holds one element (path segment `*`), a map one entry (`*`),
    /// an enum its first variant, a string `"127.0.0.1:1"` (which `NodeId` also accepts), a number `1`.
    mod field_recorder {
        use serde::de::{self, value::Error as E, DeserializeSeed, IntoDeserializer, Visitor};
        use std::{cell::RefCell, rc::Rc};

        pub type Seen = Rc<RefCell<Vec<(Vec<String>, &'static [&'static str])>>>;

        pub struct Rec {
            pub path: Vec<String>,
            pub seen: Seen,
        }

        impl Rec {
            fn at(&self, seg: &str) -> Rec {
                let mut path = self.path.clone();
                path.push(seg.to_string());
                Rec { path, seen: self.seen.clone() }
            }
        }

        macro_rules! numbers {
            ($($m:ident => $v:ident($($x:expr)?)),* $(,)?) => {
                $(fn $m<V: Visitor<'de>>(self, v: V) -> Result<V::Value, E> { v.$v($($x)?) })*
            };
        }

        impl<'de> de::Deserializer<'de> for Rec {
            type Error = E;
            numbers! {
                deserialize_u8 => visit_u64(1), deserialize_u16 => visit_u64(1), deserialize_u32 => visit_u64(1),
                deserialize_u64 => visit_u64(1), deserialize_u128 => visit_u64(1),
                deserialize_i8 => visit_i64(1), deserialize_i16 => visit_i64(1), deserialize_i32 => visit_i64(1),
                deserialize_i64 => visit_i64(1), deserialize_i128 => visit_i64(1),
                deserialize_f32 => visit_f64(1.0), deserialize_f64 => visit_f64(1.0),
                deserialize_bool => visit_bool(true), deserialize_char => visit_char('a'),
                deserialize_str => visit_str("127.0.0.1:1"), deserialize_string => visit_str("127.0.0.1:1"),
                deserialize_bytes => visit_bytes(b"a"), deserialize_byte_buf => visit_bytes(b"a"),
                deserialize_unit => visit_unit(), deserialize_any => visit_unit(), deserialize_ignored_any => visit_unit(),
                deserialize_identifier => visit_str("a"),
            }
            fn deserialize_option<V: Visitor<'de>>(self, v: V) -> Result<V::Value, E> { v.visit_some(self) }
            fn deserialize_unit_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, E> { v.visit_unit() }
            fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, v: V) -> Result<V::Value, E> {
                v.visit_newtype_struct(self)
            }
            fn deserialize_seq<V: Visitor<'de>>(self, v: V) -> Result<V::Value, E> { v.visit_seq(One(Some(self.at("*")))) }
            fn deserialize_tuple<V: Visitor<'de>>(self, _: usize, v: V) -> Result<V::Value, E> { self.deserialize_seq(v) }
            fn deserialize_tuple_struct<V: Visitor<'de>>(self, _: &'static str, _: usize, v: V) -> Result<V::Value, E> {
                self.deserialize_seq(v)
            }
            fn deserialize_map<V: Visitor<'de>>(self, v: V) -> Result<V::Value, E> {
                let value = self.at("*");
                v.visit_map(Entries { keys: ["*"][..].iter().copied(), rec: self, value: Some(value), struct_: false })
            }
            fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], v: V) -> Result<V::Value, E> {
                self.seen.borrow_mut().push((self.path.clone(), fields));
                v.visit_map(Entries { keys: fields.iter().copied(), rec: self, value: None, struct_: true })
            }
            fn deserialize_enum<V: Visitor<'de>>(self, _: &'static str, variants: &'static [&'static str], v: V) -> Result<V::Value, E> {
                v.visit_enum(FirstVariant(variants[0]))
            }
        }

        struct One(Option<Rec>);
        impl<'de> de::SeqAccess<'de> for One {
            type Error = E;
            fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, E> {
                self.0.take().map(|r| seed.deserialize(r)).transpose()
            }
        }

        struct Entries {
            keys: std::iter::Copied<std::slice::Iter<'static, &'static str>>,
            rec: Rec,
            value: Option<Rec>,
            struct_: bool,
        }
        impl<'de> de::MapAccess<'de> for Entries {
            type Error = E;
            fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, E> {
                let Some(key) = self.keys.next() else { return Ok(None) };
                if self.struct_ {
                    self.value = Some(self.rec.at(key));
                }
                seed.deserialize(IntoDeserializer::<E>::into_deserializer(key)).map(Some)
            }
            fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, E> {
                seed.deserialize(self.value.take().expect("a key first"))
            }
        }

        struct FirstVariant(&'static str);
        impl<'de> de::EnumAccess<'de> for FirstVariant {
            type Error = E;
            type Variant = Self;
            fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self), E> {
                Ok((seed.deserialize(IntoDeserializer::<E>::into_deserializer(self.0))?, self))
            }
        }
        impl<'de> de::VariantAccess<'de> for FirstVariant {
            type Error = E;
            fn unit_variant(self) -> Result<(), E> { Ok(()) }
            fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, _: T) -> Result<T::Value, E> {
                Err(de::Error::custom("a newtype variant: teach the recorder"))
            }
            fn tuple_variant<V: Visitor<'de>>(self, _: usize, _: V) -> Result<V::Value, E> {
                Err(de::Error::custom("a tuple variant: teach the recorder"))
            }
            fn struct_variant<V: Visitor<'de>>(self, _: &'static [&'static str], _: V) -> Result<V::Value, E> {
                Err(de::Error::custom("a struct variant: teach the recorder"))
            }
        }

        /// Every struct the node configuration's `Deserialize` reaches, with its fields, by path (`*` = any entry).
        pub fn fields_by_path() -> Vec<(Vec<String>, &'static [&'static str])> {
            let seen: Seen = Rc::default();
            let parsed = <super::GossipConfig as serde::Deserialize>::deserialize(Rec { path: Vec::new(), seen: seen.clone() });
            assert!(parsed.is_ok(), "the recorder reaches every field: {:?}", parsed.err());
            seen.take()
        }
    }

    /// **A correct configuration names no unknown key — every field of every table present** (#981's review, rounds 1
    /// and 2). The file is the default written out in full with a hand-written overlay that sets every `Option` to
    /// `Some`, every array (of tables included) non-empty and every map non-empty: `[gateway_tls]`, `[persistence]`,
    /// `[tls]`, `[egress]`, `[topology_policies.<group>]` with `spread_depth`, `[[egress_credentials]]` with every optional
    /// field, `[[gateway_scoped_tokens]]`, `[[gateway_named_tokens]]`, `[[gateway_consent_principals]]`,
    /// `[[mcp_bridge]]`, `[authority]`, and `[oidc]` with every field (read field by field only with `compliance`; held
    /// opaque without it).
    ///
    /// The guard's coverage is checked two ways. **Structurally, from the deserialize side:** `field_recorder` captures
    /// the field list serde's derive gives `deserialize_struct` for `GossipConfig` and every table type it reaches, and
    /// each of those fields must be in the file at its path — so a field the configuration reads but does not write back
    /// (`skip_serializing`, a `skip_serializing_if` whose default is skipped), which `unknown_keys` would falsely report,
    /// fails here by name. **By value:** the parsed configuration, as JSON, holds no `null` and no empty array or map;
    /// and it serialises back to TOML at all.
    ///
    /// **What it does not see** (round 3): a `skip_serializing_if` that skips only some values (not the default) passes
    /// this file and is refused instead by `the_config_types_serialise_every_field_and_no_enum_carries_data`, the source
    /// scan; the recorder follows only an enum's **first** variant, so a later variant's fields are not recorded — data
    /// enums are refused by the same scan; and a `#[serde(flatten)]` table, or any table not in the "reaches" list
    /// below, would be silent if the recorder failed to reach it.
    /// Seen failing first with `#[serde(skip_serializing)]` on `McpBridgeConfig::probe_interval_secs` (round 1, the
    /// value check) and on `GossipConfig::max_connections` (round 2, the structural check).
    #[test]
    fn a_correct_node_config_names_no_unknown_key() {
        let overlay = r#"
bind_address = "0.0.0.0"
bind_port = 7000
cluster_name = "c"
advertise_address = "10.0.0.5"
bootstrap_peers = ["127.0.0.1:7001"]
membership_cooldown_secs = 5
swim_udp_port = 7002
locality_path = ["eu", "rack-1"]
http_port = 8080
gateway_auth_token = "s"
gateway_a2a = true
gateway_a2a_default_skill = "ns/skill"
gateway_cors_origins = ["https://a.example.org"]
membership_authorities = ["pair:abababababababababababababababababababababababababababababababab"]
capability_authorities = ["pair:abababababababababababababababababababababababababababababababab"]
gateway_identity_issuer = "iss"
gateways = ["127.0.0.1:7003"]
protected_rpc_kinds = ["k"]
profile = "dev"
consensus_electorate = "g"
domain_profile = "open"
[gateway_tls]
cert_pem_path = "/a"
key_pem_path = "/b"
bulk_ca_pem_path = "/c"
[persistence]
base_path = "/x"
sync_mode = "Os"
snapshot_wal_threshold = 5
snapshot_interval_secs = 5
on_unreadable = "quarantine"
[tls]
cert_pem = "/a"
key_pem = "/b"
ca_cert_pem = "/c"
auto_cert_dir = "/d"
[egress]
allow_hosts = ["h.example.org"]
[topology_policies.eu]
prefer_shared_depth = 1
spread_depth = 2
spread_min_distinct = 2
enforcement = "Hard"
[[egress_credentials]]
name = "k"
host = "h.example.org"
path_prefix = "/p"
form = "header"
header = "X-Key"
username = "u"
value_env = "E"
value_file = "/f"
allow_plaintext = true
port = 8443
[[gateway_scoped_tokens]]
token = "t"
scopes = ["kv:read"]
[[gateway_named_tokens]]
name = "n"
token = "t2"
scopes = ["kv:read"]
[[gateway_consent_principals]]
name = "p"
scopes = ["grant:issue"]
signed_with = "tty"
[[mcp_bridge]]
url = "http://127.0.0.1:1/mcp"
credential = "k"
probe_interval_secs = 3
[authority]
declarations = "/d"
unit = "u"
journal = "/j"
tier = "advisory"
freshness_ms = 1
skew_ms = 1
entitle_grants = "fleet"
scope = "s"
[oidc]
issuer = "https://i.example.org"
audience = "a"
group_claim = "roles"
jwks_uri = "https://j.example.org"
exchange_audience = "x"
exchange_client_id = "c"
exchange_max_lifetime_secs = 60
exchange_token_endpoint = "https://t.example.org"
exchange_client_secret_env = "E"
[oidc.group_scopes]
ops = ["kv:read"]
"#;
        fn merge(base: &mut toml::Value, over: toml::Value) {
            match (base, over) {
                (toml::Value::Table(b), toml::Value::Table(o)) => {
                    for (k, v) in o {
                        match b.get_mut(&k) {
                            Some(slot) if slot.is_table() && v.is_table() => merge(slot, v),
                            _ => {
                                b.insert(k, v);
                            }
                        }
                    }
                }
                (b, o) => *b = o,
            }
        }
        let mut file = toml::Value::try_from(GossipConfig::default()).expect("the default serialises");
        merge(&mut file, overlay.parse::<toml::Value>().expect("the overlay is TOML"));
        let text = toml::to_string(&file).expect("the merged file serialises");
        let (parsed, unknown) = GossipConfig::parse_file_text(&text).expect("the full configuration parses");
        assert!(
            toml::Value::try_from(&parsed).is_ok(),
            "the full configuration serialises back to TOML: if it did not, `unknown_keys` would return an empty list for every file"
        );
        assert_eq!(unknown, Vec::<String>::new(), "a correct, fully populated configuration warns about nothing");
        assert_eq!(parsed.bind_port, 7000);
        assert!(parsed.authority.is_some() && !parsed.mcp_bridge.is_empty() && parsed.oidc.is_some());
        // The guard's own completeness: nothing left `None`, empty or unset in what was parsed.
        fn holes(path: &str, v: &serde_json::Value, out: &mut Vec<String>) {
            match v {
                serde_json::Value::Null => out.push(format!("{path} (None)")),
                serde_json::Value::Array(a) if a.is_empty() => out.push(format!("{path} (empty)")),
                serde_json::Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| holes(&format!("{path}[{i}]"), x, out)),
                // Without `compliance` an `[oidc]` table is held whole (`OidcNotInBuild`) and writes back empty.
                serde_json::Value::Object(m) if m.is_empty() && !(cfg!(not(feature = "compliance")) && path == "oidc") => {
                    out.push(format!("{path} (empty)"))
                }
                serde_json::Value::Object(m) => m.iter().for_each(|(k, x)| {
                    holes(&if path.is_empty() { k.clone() } else { format!("{path}.{k}") }, x, out)
                }),
                _ => {}
            }
        }
        let mut gaps = Vec::new();
        holes("", &serde_json::to_value(&parsed).expect("json"), &mut gaps);
        assert_eq!(gaps, Vec::<String>::new(), "set each of these in the overlay above, so the guard covers it");
        // Structurally: every field the deserialize side names, at its path, is in the file (`*` = any entry).
        let mut missing = Vec::new();
        let recorded = field_recorder::fields_by_path();
        assert!(recorded.iter().any(|(p, f)| p.is_empty() && f.contains(&"max_connections")), "the top level is recorded");
        for nested in ["persistence", "tls", "gateway_tls", "egress", "authority", "topology_policies.*", "egress_credentials.*",
            "gateway_scoped_tokens.*", "gateway_named_tokens.*", "gateway_consent_principals.*", "mcp_bridge.*"]
        {
            assert!(recorded.iter().any(|(p, _)| p.join(".") == nested), "the recorder reaches {nested}");
        }
        #[cfg(feature = "compliance")]
        assert!(recorded.iter().any(|(p, _)| p.join(".") == "oidc"), "the recorder reaches oidc");
        for (path, fields) in &recorded {
            let mut at: Vec<&toml::Value> = vec![&file];
            for seg in path {
                at = at
                    .into_iter()
                    .flat_map(|v| -> Vec<&toml::Value> {
                        match (v, seg.as_str()) {
                            (toml::Value::Table(t), "*") => t.values().collect(),
                            (toml::Value::Array(a), "*") => a.iter().collect(),
                            (toml::Value::Table(t), k) => t.get(k).into_iter().collect(),
                            _ => Vec::new(),
                        }
                    })
                    .collect();
            }
            #[cfg(not(feature = "compliance"))]
            if path.first().is_some_and(|p| p == "oidc") {
                continue;
            }
            let dotted = path.join(".");
            if at.is_empty() {
                missing.push(format!("{dotted} (the table itself)"));
                continue;
            }
            for f in *fields {
                if !at.iter().any(|v| v.as_table().is_some_and(|t| t.contains_key(*f))) {
                    missing.push(if dotted.is_empty() { (*f).to_string() } else { format!("{dotted}.{f}") });
                }
            }
        }
        assert_eq!(missing, Vec::<String>::new(), "fields the configuration reads that the guard's file does not set (or that do not serialise back)");
    }

    /// **`unknown_keys`' two assumptions, held by the source** (#981's review, round 3): its serialise-back diff counts
    /// as known exactly the keys the parsed configuration writes back, so (a) no configuration type here may carry
    /// `skip_serializing` or `skip_serializing_if` — a skipped value would be reported as unknown, and a skip that
    /// depends on the value passes the fully populated file — and (b) no enum here may carry data — a data variant
    /// serialises as a table whose keys the full-configuration guard's recorder does not follow past the first variant.
    /// Scans this file's code above its tests. Seen failing first with `skip_serializing_if` on
    /// `PersistenceConfig::snapshot_wal_threshold`, which the full-configuration guard passes.
    #[test]
    fn the_config_types_serialise_every_field_and_no_enum_carries_data() {
        let src = include_str!("config.rs");
        let code = &src[..src.find("#[cfg(test)]\nmod tests").expect("the tests module")];
        let why = "unknown_keys' serialise-back diff assumes every field serialises back and no enum carries data";
        // A whole-text check, not a line filter: rustfmt splits a long `#[serde(...)]` over lines, and a
        // `cfg_attr(.., serde(..))` does not start with `#[serde(`. A custom serializer can leave a key out too.
        let skips: Vec<(usize, &str)> = code
            .lines()
            .enumerate()
            .filter(|(_, l)| ["skip_serializing", "serialize_with", "serde(with"].iter().any(|p| l.contains(p)))
            .map(|(i, l)| (i + 1, l.trim()))
            .collect();
        assert!(skips.is_empty(), "{why}: a skipped or custom serialisation at {skips:?}");
        let mut data = Vec::new();
        let mut in_enum: Option<&str> = None;
        for (i, line) in code.lines().enumerate() {
            match in_enum {
                None => {
                    if let Some(rest) = line.strip_prefix("pub enum ").or_else(|| line.strip_prefix("enum ")) {
                        in_enum = Some(rest.split([' ', '{', '<']).next().unwrap_or(rest));
                    }
                }
                Some(name) => {
                    if line.starts_with('}') {
                        in_enum = None;
                        continue;
                    }
                    let t = line.trim();
                    if t.is_empty() || t.starts_with("//") || t.starts_with("#[") {
                        continue;
                    }
                    if t.contains('(') || t.contains('{') {
                        data.push(format!("{name} at line {}: {t}", i + 1));
                    }
                }
            }
        }
        assert!(data.is_empty(), "{why}: a data-carrying variant: {data:?}");
    }

    /// **A key from a newer release still loads** — the rollback property §221 keeps by warning, not refusing: a node
    /// rolled back to an older binary starts from a configuration written for a newer one. Through `load_from_file`,
    /// the door the binaries use, with the environment held.
    #[test]
    fn a_node_config_key_from_a_newer_release_still_loads() {
        let _lock = env_test_lock();
        let path = std::env::temp_dir().join(format!("mycelium-unknown-keys-{}.toml", std::process::id()));
        let text = "bind_port = 7000\nadded_in_a_later_release = true\n[a_later_table]\nlimit = 3\n";
        std::fs::write(&path, text).unwrap();
        let loaded = GossipConfig::load_from_file(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.expect("a newer release's key does not stop the node").bind_port, 7000);
        let (_, unknown) = GossipConfig::parse_file_text(text).expect("parses");
        assert_eq!(unknown, ["a_later_table", "added_in_a_later_release"], "named, not refused");
    }

    /// **A `GOSSIP_*` variable no reader consumes is named** (`deprecations.md` §221, the environment half): a misspelt
    /// variable, once, sorted; a variable `apply_env_overrides` reads, one read elsewhere (`GOSSIP_RECORD_SEED`, the
    /// binary's) and one without the prefix are not. Seen failing first with `unknown_env_vars_in` returning nothing (the
    /// old silence).
    #[test]
    fn an_unknown_gossip_env_var_is_named() {
        let names = ["PATH", "GOSSIP_BIND_PROT", "GOSSIP_BIND_PORT", "GOSSIP_RECORD_SEED", "GOSSIP_SWIM_PROBE_INTERVALL_MS", "GOSSIP_BIND_PROT", "XGOSSIP_Y"];
        assert_eq!(GossipConfig::unknown_env_vars_in(names), ["GOSSIP_BIND_PROT", "GOSSIP_SWIM_PROBE_INTERVALL_MS"]);
        for (var, _) in GossipConfig::ENV_OVERRIDES {
            assert!(GossipConfig::is_known_env_var(var), "{var} is read");
        }
        for var in GossipConfig::ENV_READ_ELSEWHERE {
            assert!(var.starts_with(GossipConfig::ENV_PREFIX) && GossipConfig::is_known_env_var(var), "{var}");
        }
    }

    /// **An unknown `GOSSIP_*` variable is warned about, not refused**, through the doors that read the environment:
    /// `unknown_env_vars` reads it from the process, and `apply_env_overrides` and `load_from_file` still succeed, the
    /// variables they do read applied, each logging one `warn!` naming it (captured in process). With the environment
    /// held (`env_test_lock`). Seen failing first (#984's review, S1) with `apply_env_overrides`' warning loop iterating
    /// an empty list: no warning captured.
    #[test]
    fn an_unknown_gossip_env_var_does_not_stop_the_load() {
        let lock = env_test_lock();
        let typo = "GOSSIP_BIND_PROT";
        let _g1 = EnvGuard(&lock, typo, std::env::var(typo).ok());
        let _g2 = EnvGuard(&lock, "GOSSIP_MAX_SEEN_ENTRIES", std::env::var("GOSSIP_MAX_SEEN_ENTRIES").ok());
        set_test_env(&lock, typo, Some("7001"));
        set_test_env(&lock, "GOSSIP_MAX_SEEN_ENTRIES", Some("4321"));
        let unknown = GossipConfig::unknown_env_vars();
        assert!(unknown.iter().any(|v| v == typo), "the misspelt variable is named: {unknown:?}");
        assert!(!unknown.iter().any(|v| v == "GOSSIP_MAX_SEEN_ENTRIES"), "a read variable is not");
        let mut cfg = GossipConfig::default();
        let warned = warnings_during(|| cfg.apply_env_overrides().expect("an unknown variable refuses nothing"));
        assert_eq!(cfg.max_seen_entries, 4321, "the known variables still apply");
        let named = |w: &[String]| w.iter().filter(|m| m.contains("unknown environment variable") && m.contains("`GOSSIP_BIND_PROT`")).count();
        assert_eq!(named(&warned), 1, "apply_env_overrides warns once, by name: {warned:?}");
        assert!(!warned.iter().any(|m| m.contains("GOSSIP_MAX_SEEN_ENTRIES")), "not about a read variable: {warned:?}");
        let path = std::env::temp_dir().join(format!("mycelium-unknown-env-{}.toml", std::process::id()));
        std::fs::write(&path, "bind_port = 7000\n").unwrap();
        let mut loaded = None;
        let warned = warnings_during(|| loaded = Some(GossipConfig::load_from_file(&path)));
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.expect("ran").expect("load_from_file warns and loads").bind_port, 7000);
        assert_eq!(named(&warned), 1, "load_from_file warns once, by name: {warned:?}");
    }

    /// **A configuration that names the removed node-as-caller mode is refused, never ignored** (3.0.0). Without its
    /// field, `gateway_caller_profile` would be an unknown key, warned about and passed over — so a file or an
    /// environment that asks for `legacy` would start a gateway that behaves otherwise. Refused by name through both
    /// doors a node reads its configuration by, the message naming the replacement; so is any other value.
    /// `secure` names the one behaviour there is: the node starts, and says the setting does nothing. Seen failing
    /// first on 2.46.0: both doors accepted `legacy`.
    #[test]
    fn the_removed_gateway_caller_profile_is_refused_by_name() {
        let lock = env_test_lock();
        let var = "GOSSIP_GATEWAY_CALLER_PROFILE";
        let _g = EnvGuard(&lock, var, std::env::var(var).ok());
        set_test_env(&lock, var, None);
        let path = std::env::temp_dir().join(format!("mycelium-caller-profile-{}.toml", std::process::id()));
        let load = |value: &str| {
            std::fs::write(&path, format!("bind_port = 7000\ngateway_caller_profile = {value}\n")).unwrap();
            GossipConfig::load_from_file(&path)
        };
        let refused = |door: &str, r: Result<GossipConfig, GossipError>| match r {
            Err(GossipError::InvalidField { field: "gateway_caller_profile", reason }) => {
                assert!(reason.contains("removed in 3.0.0") && reason.contains("caller context"), "{door}: {reason}");
            }
            other => panic!("{door}: refused by name, got {:?}", other.map(|c| c.bind_port)),
        };
        for value in ["\"legacy\"", "\"Legacy\"", "\"lgeacy\"", "\"\"", "true"] {
            refused(&format!("file {value}"), load(value));
        }
        // Written after a table header, the key belongs to that table: refused there too.
        // `secure` starts wherever it stands. Seen failing first: refused as "not a string" in an array table and under a
        // name holding a dot, where the value was looked up by the printed path.
        let row = "[[gateway_named_tokens]]\nname = \"ci\"\ntoken = \"t0ken-of-some-length\"\nscopes = [\"kv:read\"]\n";
        for table in ["[tls]\nauto_cert_dir = \"x\"\n", row, "[topology_policies.\"eu.west\"]\n"] {
            let parse = |value: &str| GossipConfig::parse_file_text(&format!("bind_port = 7000\n{table}gateway_caller_profile = \"{value}\"\n")).map(|(c, _)| c);
            refused(&format!("file, under {table}"), parse("legacy"));
            assert!(parse("secure").is_ok(), "`secure` under {table}: {:?}", parse("secure").err());
        }
        // Another key that ends in the name is another key.
        let (_, unknown) = GossipConfig::parse_file_text("\"app.gateway_caller_profile\" = \"legacy\"\n").expect("not the removed key");
        assert_eq!(unknown, ["app.gateway_caller_profile"], "warned about as any unknown key is");
        let mut loaded = None;
        let warned = warnings_during(|| loaded = Some(load("\"secure\"")));
        assert_eq!(loaded.expect("ran").expect("`secure` still loads").bind_port, 7000);
        let named = |w: &[String]| w.iter().filter(|m| m.contains("gateway_caller_profile") && m.contains("no effect")).count();
        assert_eq!(named(&warned), 1, "said once, as a removed setting: {warned:?}");
        assert!(!warned.iter().any(|m| m.contains("misspelt")), "not as a misspelt key: {warned:?}");

        std::fs::write(&path, "bind_port = 7000\n").unwrap();
        for value in ["legacy", " LEGACY ", "lgeacy", ""] {
            set_test_env(&lock, var, Some(value));
            refused(&format!("env {value:?}"), GossipConfig::load_from_file(&path));
            refused(&format!("env {value:?}, no file"), GossipConfig::default().apply_env_overrides().map(|()| GossipConfig::default()));
        }
        set_test_env(&lock, var, Some("secure"));
        let warned = warnings_during(|| GossipConfig::default().apply_env_overrides().expect("`secure` still applies"));
        assert_eq!(warned.iter().filter(|m| m.contains(var) && m.contains("no effect")).count(), 1, "{warned:?}");
        let _ = std::fs::remove_file(&path);
    }

    /// The `warn!` messages logged while `f` runs on this thread: a minimal subscriber, so the test needs no logging
    /// crate (the shape of `warnings_during` in `src/agent/declared_authority_tests.rs`).
    fn warnings_during(f: impl FnOnce()) -> Vec<String> {
        use std::sync::{Arc, Mutex};
        use tracing::field::{Field, Visit};
        struct Capture(Arc<Mutex<Vec<String>>>);
        struct Message(String);
        impl Visit for Message {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        impl tracing::Subscriber for Capture {
            fn enabled(&self, _: &tracing::Metadata<'_>) -> bool { true }
            fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id { tracing::span::Id::from_u64(1) }
            fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
            fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
            fn event(&self, e: &tracing::Event<'_>) {
                if *e.metadata().level() == tracing::Level::WARN {
                    let mut m = Message(String::new());
                    e.record(&mut m);
                    self.0.lock().unwrap_or_else(|p| p.into_inner()).push(m.0);
                }
            }
            fn enter(&self, _: &tracing::span::Id) {}
            fn exit(&self, _: &tracing::span::Id) {}
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        tracing::subscriber::with_default(Capture(Arc::clone(&seen)), f);
        let out = seen.lock().unwrap_or_else(|p| p.into_inner()).clone();
        #[allow(clippy::let_and_return)] // the guard must drop before `seen` does
        out
    }

    /// Serialises every test that mutates `GOSSIP_*` env vars: `apply_env_overrides`
    /// reads ALL of them, so two env tests racing in parallel threads observe each
    /// other's garbage. Recovers from poisoning (a failing env test must not cascade).
    fn env_test_lock() -> std::sync::MutexGuard<'static, ()> {
        static ENV_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Restores (or removes) an env var on drop. Borrows the `env_test_lock()` guard, so the
    /// borrow checker keeps the lock held for the guard's whole lifetime.
    struct EnvGuard<'a>(&'a std::sync::MutexGuard<'static, ()>, &'static str, Option<String>);
    impl Drop for EnvGuard<'_> {
        fn drop(&mut self) {
            set_test_env(self.0, self.1, self.2.as_deref());
        }
    }

    /// Sets (`Some`) or removes (`None`) a process env var — the crate's one `unsafe` site, test
    /// code only (the crate is `#![deny(unsafe_code)]`, post-360 P3). It takes the
    /// `env_test_lock()` guard as a parameter, so a caller must hold a lock guard to reach it (the type
    /// admits any `Mutex<()>` guard; every caller passes `env_test_lock()`'s).
    #[allow(unsafe_code)]
    fn set_test_env(_held: &std::sync::MutexGuard<'_, ()>, var: &str, value: Option<&str>) {
        // SAFETY — the hazard, stated honestly: edition 2024 makes `set_var`/`remove_var` unsafe
        // because a concurrent read of the environment from ANY thread (a C `getenv`, e.g. inside
        // name resolution or time-zone lookup) can observe the environment mid-update. The lock
        // serialises only the tests that take it; Rust's own `std::env` reads and writes are
        // serialised against each other by std's internal lock, so the residual race is a libc
        // `getenv` on another test thread. That is tolerated here because it is test code (the
        // worst outcome is a crashed test run, never production state) and no production path in
        // this crate writes the environment.
        unsafe {
            match value {
                Some(v) => std::env::set_var(var, v),
                None => std::env::remove_var(var),
            }
        }
    }

    /// `ENV_OVERRIDES` names every variable `apply_env_overrides` reads, and only those, each with a field the JSON
    /// form carries at the top level — so `doctor`'s environment attribution (ER46) cannot miss a variable added
    /// later. Read from this file's own text, between the function's signature and the next function's.
    #[test]
    fn env_overrides_table_names_every_variable_read() {
        let src = include_str!("config.rs");
        let start = src.find("pub fn apply_env_overrides(&mut self)").expect("the function");
        let body = &src[start..];
        let body = &body[..body.find("pub fn load_from_file").expect("the next function")];
        let read: std::collections::BTreeSet<&str> = body
            .split("env::var(\"")
            .skip(1)
            .map(|rest| &rest[..rest.find('"').expect("a closing quote")])
            .collect();
        let table: std::collections::BTreeSet<&str> = GossipConfig::ENV_OVERRIDES.iter().map(|(v, _)| *v).collect();
        assert_eq!(table.len(), GossipConfig::ENV_OVERRIDES.len(), "a variable named twice");
        assert_eq!(read, table, "the variables apply_env_overrides reads and the table names");
        // Every `"GOSSIP_…"` string in the body, however it reaches `env::var` — a `const`, a helper's argument —
        // is in the table too (#862's review, M3): the literal-call scan alone misses a read through a name.
        let named: std::collections::BTreeSet<&str> = body
            .split("\"GOSSIP_")
            .skip(1)
            .map(|rest| &rest[..rest.find('"').expect("a closing quote")])
            .collect();
        for name in named {
            let var = format!("GOSSIP_{name}");
            // A message that quotes a variable (`GOSSIP_X={other:?} is not …`) names the variable before `=`.
            let var = var.split(['=', ' ']).next().unwrap_or(&var).to_string();
            assert!(table.contains(var.as_str()), "apply_env_overrides names {var}, which ENV_OVERRIDES does not");
        }
        let fields = serde_json::to_value(GossipConfig::default()).expect("serialises");
        for (var, field) in GossipConfig::ENV_OVERRIDES {
            assert!(fields.get(field).is_some(), "{var} names `{field}`, which the JSON form does not carry");
            assert!(body.contains(&format!("self.{field} =")), "{var}: apply_env_overrides never sets `{field}`");
        }
    }

    #[test]
    fn apply_env_overrides_sets_field() {
        let _lock = env_test_lock();
        let var = "GOSSIP_MAX_SEEN_ENTRIES";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        set_test_env(&_lock, var, Some("12345"));
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides().expect("apply_env_overrides must not fail");
        assert_eq!(cfg.max_seen_entries, 12345);
    }

    /// R7: the bulk payload cap is bounded at both ends and read from the environment.
    #[test]
    fn max_bulk_payload_bytes_is_bounded_and_env_settable() {
        let mut cfg = GossipConfig::default();
        assert_eq!(cfg.max_bulk_payload_bytes, DEFAULT_MAX_BULK_PAYLOAD_BYTES);
        assert!(cfg.validate().is_ok());
        for bad in [0, MAX_BULK_PAYLOAD_BYTES_CEILING + 1] {
            cfg.max_bulk_payload_bytes = bad;
            match cfg.validate() {
                Err(GossipError::InvalidField { field: "max_bulk_payload_bytes", .. }) => {}
                other => panic!("{bad}: expected a refusal naming max_bulk_payload_bytes, got {other:?}"),
            }
        }
        cfg.max_bulk_payload_bytes = MAX_BULK_PAYLOAD_BYTES_CEILING;
        assert!(cfg.validate().is_ok(), "the ceiling itself is accepted");

        let _lock = env_test_lock();
        let var = "GOSSIP_MAX_BULK_PAYLOAD_BYTES";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());
        set_test_env(&_lock, var, Some("1048576"));
        let mut cfg = GossipConfig::default();
        cfg.apply_env_overrides().expect("a number parses");
        assert_eq!(cfg.max_bulk_payload_bytes, 1_048_576);
        set_test_env(&_lock, var, Some("lots"));
        assert!(GossipConfig::default().apply_env_overrides().is_err(), "a non-number is refused");
    }

    #[test]
    fn validate_rejects_max_connections_above_limit() {
        let mut cfg = GossipConfig::default();
        cfg.max_connections = 65536;
        assert!(cfg.validate().is_err(), "max_connections = 65536 should fail validation");
    }

    #[test]
    fn validate_rejects_reconnect_backoff_above_limit() {
        let mut cfg = GossipConfig::default();
        cfg.reconnect_backoff_secs = 301;
        assert!(cfg.validate().is_err(), "reconnect_backoff_secs = 301 should fail validation");
    }

    #[test]
    fn validate_rejects_zero_ping_peer_sample_size() {
        let mut cfg = GossipConfig::default();
        cfg.ping_peer_sample_size = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_zero_tcp_accept_backlog() {
        let mut cfg = GossipConfig::default();
        cfg.tcp_accept_backlog = 0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_rejects_excessive_health_check_interval() {
        let mut cfg = GossipConfig::default();
        cfg.health_check_interval_secs = 3601;
        assert!(cfg.validate().is_err(), "health_check_interval_secs = 3601 should fail validation");
    }

    #[test]
    fn validate_rejects_http_port_equal_to_bind_port() {
        // Falsification probe (analysis Run 23, dims 6/7): the documented
        // "http_port and bind_port must differ" invariant must surface a *typed*
        // FieldConflict — not silently pass validation, and not panic.
        let mut cfg = GossipConfig::default();
        cfg.http_port = Some(cfg.bind_port);
        match cfg.validate() {
            Err(GossipError::FieldConflict { field_a, field_b, .. }) => {
                assert_eq!(
                    (field_a, field_b),
                    ("http_port", "bind_port"),
                    "conflict must name the two offending fields"
                );
            }
            other => panic!("expected FieldConflict for http_port == bind_port, got {other:?}"),
        }
    }

    /// M2 Run-28 probe (dim 7 — configurability): a malformed or out-of-range
    /// `GOSSIP_*` env value must surface as a typed `GossipError::Parse`, never
    /// a panic, and must leave the config field untouched.
    /// PASSED at Run 28 — kept as a regression gate.
    #[test]
    fn apply_env_overrides_rejects_malformed_value_with_typed_error() {
        let _lock = env_test_lock();
        let var = "GOSSIP_BIND_PORT";
        let _guard = EnvGuard(&_lock, var, std::env::var(var).ok());

        for bad in ["not-a-port", "99999999", "-1", ""] {
            set_test_env(&_lock, var, Some(bad));
            let mut cfg = GossipConfig::default();
            let before = cfg.bind_port;
            match cfg.apply_env_overrides() {
                Err(GossipError::Parse(_)) => {
                    assert_eq!(cfg.bind_port, before, "field must be untouched on parse failure ({bad:?})");
                }
                Ok(())   => panic!("malformed GOSSIP_BIND_PORT={bad:?} was silently accepted"),
                Err(e)   => panic!("expected GossipError::Parse for {bad:?}, got {e:?}"),
            }
        }
    }
}

#[cfg(test)]
mod config_fuzz {
    use super::GossipConfig;
    use proptest::prelude::*;

    proptest! {
        // Comprehensive input-fuzz gate (audit 2026-07-15, pass-4 sweep): validate() must never PANIC
        // on ANY numeric config — it returns Ok/Err. Runs under overflow-checks, so an unguarded `*`/`+`
        // on a config field (the SWIM-zero / config-arithmetic family) fails it. Coverage is the point:
        // no operator-supplied value should crash validation or the arithmetic it performs.
        #[test]
        fn fuzz_validate_never_panics(
            ttl           in any::<u8>(),
            max_conn      in any::<usize>(),
            probe_int     in any::<u64>(),
            probe_to      in any::<u64>(),
            susp_to       in any::<u64>(),
            hc_int        in any::<u64>(),
            jitter        in any::<u64>(),
            drift         in any::<u64>(),
            reorder_hold  in any::<u64>(),
            reorder_depth in any::<usize>(),
            store_cap     in any::<usize>(),
            window        in any::<u64>(),
            frames_sec    in any::<u64>(),
            fanout        in any::<usize>(),
            detector      in any::<bool>(),
        ) {
            let mut cfg = GossipConfig::default();
            cfg.default_ttl                = ttl;
            cfg.max_connections            = max_conn;
            cfg.swim_failure_detector      = detector;
            cfg.swim_probe_interval_ms     = probe_int;
            cfg.swim_probe_timeout_ms      = probe_to;
            cfg.swim_suspicion_timeout_ms  = susp_to;
            cfg.health_check_interval_secs = hc_int;
            cfg.health_check_max_jitter_ms = jitter;
            cfg.max_clock_drift_ms         = drift;
            cfg.signal_reorder_max_hold_ms = reorder_hold;
            cfg.signal_reorder_max_depth   = reorder_depth;
            cfg.max_store_entries          = store_cap;
            cfg.signal_window_secs         = window;
            cfg.max_inbound_frames_per_sec = frames_sec;
            cfg.gossip_fanout              = fanout;
            let _ = cfg.validate(); // must return, never panic
        }
    }
}

#[cfg(test)]
mod validate_persistence_tests {
    use super::*;

    /// `validate()` reads; it never creates (adopter-surface X1). Before this test the validator probed
    /// with `create_dir_all`, so loading a configuration created its data directory.
    #[test]
    fn validate_does_not_create_the_persistence_base_path() {
        let dir = std::env::temp_dir().join(format!("mycelium-validate-absent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg: GossipConfig = toml::from_str(&format!("[persistence]\nbase_path = \"{}\"\n", dir.display())).expect("parses");
        cfg.validate().expect("an absent, creatable path is not a validation error");
        assert!(!dir.exists(), "validate() created the persistence base path");
        // The read-only check reads the nearest existing ancestor; a file in the way is named.
        let file = std::env::temp_dir().join(format!("mycelium-validate-file-{}", std::process::id()));
        fs::write(&file, b"x").unwrap();
        assert_eq!(persistence_base_path_problem(&file.join("under")), Some("the nearest existing path is not a directory"));
        assert_eq!(persistence_base_path_problem(&dir), None);
        // A relative path that does not exist yet resolves against the current directory, which does.
        assert_eq!(persistence_base_path_problem(std::path::Path::new("mycelium-validate-relative-absent/under")), None);
        let _ = fs::remove_file(&file);
    }
}
