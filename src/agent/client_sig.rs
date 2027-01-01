//! A client's own signature on a gateway call — `cs` and `cn` (identity-and-lifecycle I1, decision D1′).
//!
//! ## What it is
//!
//! A service holding a client certificate (`mycelium tls issue --client`, `client_cert.rs`) signs each call it makes
//! through a gateway door with the certificate's key, and sends the signature in `params._meta`:
//!
//! - `cs` = `{ "f": the fleet's id, "k": base64(key, 32 bytes), "sig": the signature, as a record carries it }`;
//! - `cn` = `{ "t": issued_at_ms, "i": instance (16 lowercase hex), "c": counter }`.
//!
//! The signature is `call/client` in the signing envelope, for **one fleet** (`docs/reference/signatures.md`): two fleets
//! can hold a certificate for one key, and what a client signs for the first says nothing in the second. It is over
//! [`client_signature_payload`]: the principal the call is made as, the operation, the
//! resource before `@`, the arguments' digest over their canonical form (RFC 8785, [`canonical_json`]; the possession
//! proof holds the same digest), and `cn`. **Published format**: the SDKs compute the
//! same bytes, and `tests/fixtures/sig-v3/call__client.json` pins them in Rust, jest and pytest.
//!
//! ## Where it is checked
//!
//! The gateway carries `cs` and `cn` into the caller envelope as it carries a mandate, and the provider checks them
//! at its receive boundary (`gateway_caller::verify`), before any cache: the signature by `k`; `k` the **current**
//! key of the envelope's principal (`client_cert::client_key_standing`: a superseded or unknown key is refused);
//! the binding — the operation, resource and arguments the provider is about to act on are the ones signed; the
//! issue time inside the caller envelope's freshness window. Then `verify_received` admits `cn` once
//! ([`ClientReplayWindows`]).
//!
//! `instance` is a random 64-bit id a process draws once, so two processes under one certificate share the key and
//! no counter: without it their `(t, 5)` and `(t, 5)` would be one key and the second refused as a replay.
//!
//! `cs`/`cn` authenticate themselves, and the gateway's own signature covers a digest of them, so a relay that strips
//! them is refused (`gateway_caller::beside`). A gateway that leaves them out makes the call unsigned, which, for a principal with a client certificate on record, the gateway's door and the
//! provider each refuse, `client_signature_required` (identity-and-lifecycle §9 O3; counted only from 2.40.0 until then).

#[cfg(feature = "tls")]
use mycelium_core::sig;
#[cfg(feature = "tls")]
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

#[cfg(feature = "tls")]
/// The most `(t, c)` entries one instance keeps inside the freshness window; past it the oldest is evicted and
/// becomes that instance's floor (refused at or below), as the caller envelope's window does.
pub(crate) const CLIENT_WINDOW_PER_INSTANCE: usize = 65_536;
#[cfg(feature = "tls")]
/// The most instances one `(principal, key)` keeps inside the freshness window. A new instance past it is refused
/// (counted): only the key's holder can mint instances, so this bounds the memory a stolen key can take.
pub(crate) const CLIENT_INSTANCES_PER_KEY: usize = 1_024;

/// `cs`: who signed, and the signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientSignature {
    /// The fleet the client signs for: its id, 64 lowercase hex digits. The signature holds it; this copy only lets a node
    /// of another fleet say so (`client_signature_wrong_fleet`).
    pub f: String,
    /// Base64 of the client certificate's Ed25519 key (32 bytes).
    pub k: String,
    /// The signature over [`client_signature_payload`], as a record carries it: one base64 string (`sig::Signature`).
    pub sig: String,
}

/// `cn`: when, from which process, and its count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientNonce {
    /// The client's wall clock (ms) when it signed.
    pub t: u64,
    /// The process's instance id: 16 lowercase hex digits (a `u64`, as hex so a JSON reader keeps all 64 bits).
    pub i: String,
    /// Monotonic within the process.
    pub c: u64,
}

impl ClientNonce {
    /// The instance id, if `i` is 16 lowercase hex digits.
    pub fn instance(&self) -> Option<u64> {
        (self.i.len() == 16 && self.i.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
            .then(|| u64::from_str_radix(&self.i, 16).ok())
            .flatten()
    }
}

/// What a client signs, as `call/client`: the principal, the operation and the resource — the bare
/// resource, `tool:{name}` or `skill:{id}`, **whole**, so a name holding `@` is bound in full and no provider is named
/// (#745's confirm round) — each as a `u32` little-endian length and its bytes, then the arguments' 32-byte digest, then `issued_at_ms`,
/// `instance` and `counter` as `u64` little-endian.
pub fn client_signature_payload(
    principal: &str,
    operation: &str,
    resource: &str,
    arguments_digest: &[u8; 32],
    issued_at_ms: u64,
    instance: u64,
    counter: u64,
) -> Vec<u8> {
    let mut out = Vec::new();
    for part in [principal.as_bytes(), operation.as_bytes(), resource.as_bytes()] {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        out.extend_from_slice(part);
    }
    out.extend_from_slice(arguments_digest);
    out.extend_from_slice(&issued_at_ms.to_le_bytes());
    out.extend_from_slice(&instance.to_le_bytes());
    out.extend_from_slice(&counter.to_le_bytes());
    out
}

/// SHA-256 of the arguments' canonical form: [`canonical_json`], RFC 8785 (JCS), which
/// the three languages reproduce byte for byte — `serde_json`'s own encoding writes `0.00001` and (since 1.0.157)
/// `1e+16`, Python's `json.dumps` as `1e-05` and `1e+16`, JavaScript's as `1e+21` (#742's review, finding 1). The
/// digest is of the value parsed from the body, so it needs the same double every language reads: serde_json's
/// `float_roundtrip` (both crates' Cargo.toml; `scripts/check-serde-float-roundtrip.sh`).
pub fn client_arguments_digest(arguments: &serde_json::Value) -> [u8; 32] {
    use sha2::Digest as _;
    sha2::Sha256::digest(canonical_json(arguments).as_bytes()).into()
}

/// A JSON value in the JSON Canonicalization Scheme (RFC 8785): no whitespace; object members sorted by their names'
/// UTF-16 code units; strings escaped as ECMAScript's `JSON.stringify` escapes them (`"`, `\\`, the short forms
/// `\b \f \n \r \t`, other controls as `\u00xx`, everything else literal); numbers as ECMAScript's
/// `Number.prototype.toString` writes the IEEE-754 double. An integer beyond ±2^53 is written as the double it rounds
/// to, as a JavaScript client would have parsed it.
///
/// This is the one implementation in the workspace: the client signature's arguments digest and the AgentFacts
/// signatures (`mycelium-agentfacts`, #933) read it. A value signed over it does not depend on `serde_json`'s number formatter (which changed in 1.0.157, `deprecations.md` §201). Where the
/// bytes bind a value a reader acts on, refuse one [`holds_unsafe_integer`] finds first (or use [`canonical_json_exact`],
/// which refuses integer literals only): this form writes two integers beyond ±2^53 alike.
pub fn canonical_json(value: &serde_json::Value) -> String {
    let mut out = String::new();
    write_jcs(value, &mut out);
    out
}

/// [`canonical_json`], refusing ([`UnsafeInteger`]) a value that holds, at any depth, an **integer literal** outside
/// ±(2^53 − 1) (#933). RFC 8785 writes such an integer as the double it rounds to, so `9007199254740993` and
/// `9007199254740992` give the same bytes and one could be swapped for the other under a signature that still
/// verifies; refused, the bytes bind exactly the value a reader parses. A **float** is not refused, whatever its
/// magnitude: RFC 8785 writes each double its own way (`1e16` as `10000000000000000`, `6.022e23` as `6.022e+23`), so
/// a schema bound of `1e308` stays signable. That is where this differs from [`holds_unsafe_integer`], which the client
/// signature uses and which also refuses an integral float of 2^53 or more, the line the SDKs draw. What JCS does
/// **not** separate: `2` and `2.0`, `0` and `-0.0` give the same bytes. JavaScript cannot tell them apart, but a
/// typed reader can (`serde_json::Value` holds `2` as an integer and `2.0` as a float, and `as_u64` answers only the
/// first), so a reader of signed bytes acts on the value parsed from **the bytes that verified**, never on the value
/// as presented beside the signature (#933's review: a member rewriting a signed `2` as `2.0` keeps the signature).
pub fn canonical_json_exact(value: &serde_json::Value) -> Result<String, UnsafeInteger> {
    if holds_unsafe_integer_literal(value) {
        return Err(UnsafeInteger);
    }
    Ok(canonical_json(value))
}

/// Does `value` hold, at any depth, an integer literal (a number `serde_json` keeps as `u64` or `i64`) outside
/// ±(2^53 − 1)? Floats are not judged: [`canonical_json`] writes every double distinctly.
fn holds_unsafe_integer_literal(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::Number(n) => n.as_u64().map(|u| u > MAX_SAFE_INTEGER).or_else(|| n.as_i64().map(|i| i.unsigned_abs() > MAX_SAFE_INTEGER)).unwrap_or(false),
        Value::Array(items) => items.iter().any(holds_unsafe_integer_literal),
        Value::Object(map) => map.values().any(holds_unsafe_integer_literal),
        _ => false,
    }
}

fn write_jcs(value: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&jcs_number(n)),
        Value::String(s) => jcs_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs(v, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, k) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                jcs_string(k, out);
                out.push(':');
                write_jcs(&map[k], out);
            }
            out.push('}');
        }
    }
}

fn jcs_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

fn jcs_number(n: &serde_json::Number) -> String {
    if let Some(u) = n.as_u64()
        && u <= MAX_SAFE_INTEGER
    {
        return u.to_string();
    }
    if let Some(i) = n.as_i64()
        && i.unsigned_abs() <= MAX_SAFE_INTEGER
    {
        return i.to_string();
    }
    es_number(n.as_f64().unwrap_or(f64::NAN))
}

/// ECMAScript's `Number::toString` for a finite double, from the shortest round-trip digits.
fn es_number(x: f64) -> String {
    if x == 0.0 || !x.is_finite() {
        // JSON has no NaN or infinity; -0 is written "0".
        return "0".into();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    // The digits: the shortest that round-trip, and of those the closest, a tie going to the even digit — what
    // ECMAScript's `Number::toString` chooses and Python's `repr` with it. `ryu` chooses them so (it is what `ryu-js`
    // and `serde_jcs` build on); `{:e}` rounds a tie up, so `1000000000000000.25` came out `…000.3` where JavaScript
    // and Python write `…000.2` (#750's review: 1 220 of 299 896 sampled doubles differed). `ryu` writes `d.ddd`,
    // `ddd.d` or `de±x`; only its digits and their decimal point are read.
    let mut buf = ryu::Buffer::new();
    let text = buf.format_finite(x.abs());
    let (mantissa, exp) = text.split_once('e').unwrap_or((text, "0"));
    let (int_part, frac_part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all = format!("{int_part}{frac_part}");
    let leading = all.len() - all.trim_start_matches('0').len();
    let digits = all.trim_start_matches('0').trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let k = digits.len() as i64;
    // `n` is where the decimal point falls after the digits' first: the value is 0.d₁d₂… × 10ⁿ.
    let n = int_part.len() as i64 - leading as i64 + exp.parse::<i64>().unwrap_or(0);
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e = if e < 0 { format!("-{}", -e) } else { format!("+{e}") };
        if k == 1 { format!("{digits}e{e}") } else { format!("{}.{}e{e}", &digits[..1], &digits[1..]) }
    };
    format!("{sign}{body}")
}

/// What a door signs as for one call: the operation, the resource and the arguments the provider will act on. A
/// `tools/call` is `("tools/call", "tool:{name}", arguments)`; an A2A send is `("skill.invoke", "skill:{id}",
/// {"text": message})`.
///
/// Refuses ([`UnsafeInteger`]) arguments holding an integer outside ±(2^53 − 1): RFC 8785 writes it as the nearest
/// double, so `9007199254740993` and `9007199254740992` would digest the same while the tool receives the exact
/// integer, and a relay could swap one for the other under a signature that still verifies (#742's confirm round).
/// Send large ids as strings.
pub fn door_binding_mcp(name: &str, arguments: &serde_json::Value) -> Result<(String, String, [u8; 32]), UnsafeInteger> {
    if holds_unsafe_integer(arguments) {
        return Err(UnsafeInteger);
    }
    Ok(("tools/call".into(), format!("tool:{name}"), client_arguments_digest(arguments)))
}

/// A signed call's arguments held an integral number outside ±(2^53 − 1), which the canonical form cannot bind
/// exactly ([`door_binding_mcp`], [`canonical_json_exact`]). Send it as a string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnsafeInteger;

impl std::fmt::Display for UnsafeInteger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("an integer outside ±(2^53 - 1) cannot be bound exactly by a client signature: send it as a string")
    }
}

impl std::error::Error for UnsafeInteger {}

/// Does `value` hold, at any depth, a number whose magnitude is 2^53 or more, float or not (`1e16`, `6.022e23`)? An
/// integer literal is judged exactly; a float by its value — every double of that magnitude is an integer, and
/// JavaScript cannot tell `1e16` from `10000000000000000`, so the three languages draw the line in the same place.
pub fn holds_unsafe_integer(value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                u > MAX_SAFE_INTEGER
            } else if let Some(i) = n.as_i64() {
                i.unsigned_abs() > MAX_SAFE_INTEGER
            } else {
                n.as_f64().is_some_and(|f| f.fract() == 0.0 && f.abs() > MAX_SAFE_INTEGER as f64)
            }
        }
        Value::Array(items) => items.iter().any(holds_unsafe_integer),
        Value::Object(map) => map.values().any(holds_unsafe_integer),
        _ => false,
    }
}

/// [`door_binding_mcp`] for an A2A send of `text` to `skill_id`.
pub fn door_binding_a2a(skill_id: &str, text: &str) -> (String, String, [u8; 32]) {
    ("skill.invoke".into(), format!("skill:{skill_id}"), client_arguments_digest(&serde_json::json!({ "text": text })))
}

#[cfg(feature = "tls")]
/// A service's signer: its certificate's key and principal, one instance id drawn at construction, and a counter.
/// Sign each call with [`ClientSigner::sign`] and send the result as `params._meta.cs` / `cn`
/// ([`ClientSigner::meta`]).
pub struct ClientSigner {
    key: sig::SecretKey,
    principal: String,
    fleet: sig::FleetId,
    instance: u64,
    counter: AtomicU64,
}

#[cfg(feature = "tls")]
impl std::fmt::Debug for ClientSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSigner").field("principal", &self.principal).field("instance", &self.instance).finish()
    }
}

#[cfg(feature = "tls")]
impl ClientSigner {
    /// A signer for `principal` (`token:{issuer}/{name}`, as the certificate names it) in `fleet`, drawing its instance id
    /// through the replay seam. `mycelium tls issue --client` writes both to `client-{issuer}-{name}.json`: take the fleet's
    /// id from there. Never ask a gateway for it, for then the gateway chooses the fleet the client signs for.
    pub fn new(key: ed25519_dalek::SigningKey, principal: impl Into<String>, fleet: sig::FleetId) -> Self {
        let instance = mycelium_core::sim_seam::rng_u64_from("client-sig/instance", 0);
        Self::with_instance(key, principal, fleet, instance)
    }

    /// A signer from `client_file`, the text of the `client-{issuer}-{name}.json` that `mycelium tls issue --client` writes
    /// beside `key`: it names the principal and the fleet. `Err` says why the text is not one.
    pub fn from_client_file(key: ed25519_dalek::SigningKey, client_file: &str) -> Result<Self, String> {
        let (principal, fleet) = mycelium_core::tls::read_client_file(client_file)?;
        if !principal.strip_prefix("token:").and_then(|p| p.split_once('/')).is_some_and(|(issuer, name)| !issuer.is_empty() && !name.is_empty()) {
            return Err(format!("its principal is {principal:?}, not a service's (token:<issuer>/<name>)"));
        }
        Ok(Self::new(key, principal, fleet))
    }

    /// A signer with a given instance id (a test, or a replay taking the recorded one).
    pub fn with_instance(key: ed25519_dalek::SigningKey, principal: impl Into<String>, fleet: sig::FleetId, instance: u64) -> Self {
        Self { key: sig::SecretKey::ed25519(&key), principal: principal.into(), fleet, instance, counter: AtomicU64::new(0) }
    }

    /// Sign one call at `issued_at_ms`. Each call takes the next counter.
    pub fn sign_at(&self, operation: &str, resource: &str, arguments_digest: &[u8; 32], issued_at_ms: u64) -> (ClientSignature, ClientNonce) {
        debug_assert!(
            resource.rsplit_once('@').is_none_or(|(_, tail)| tail.parse::<crate::NodeId>().is_err()),
            "a client signature's resource is bare (`tool:x`, never `tool:x@node`): {resource}"
        );
        use base64::Engine as _;
        let counter = self.counter.fetch_add(1, Ordering::Relaxed);
        let payload = client_signature_payload(&self.principal, operation, resource, arguments_digest, issued_at_ms, self.instance, counter);
        let sig = sig::sign(&sig::domain::CALL_CLIENT, self.fleet, &self.key, &payload).expect("an Ed25519 key signs");
        let k = base64::engine::general_purpose::STANDARD.encode(self.key.public().as_bytes());
        (
            ClientSignature { f: self.fleet.to_string(), k, sig: sig.to_base64() },
            ClientNonce { t: issued_at_ms, i: format!("{:016x}", self.instance), c: counter },
        )
    }

    /// [`Self::sign_at`] on the wall clock. `resource` is the **bare** resource — `tool:x`, never `tool:x@node` — as
    /// [`door_binding_mcp`] and [`door_binding_a2a`] return it: the signature binds it whole.
    pub fn sign(&self, operation: &str, resource: &str, arguments_digest: &[u8; 32]) -> (ClientSignature, ClientNonce) {
        self.sign_at(operation, resource, arguments_digest, mycelium_core::sim_seam::wall_now_ms())
    }

    /// Sign a `tools/call` of `name` with `arguments` ([`door_binding_mcp`]); refuses arguments holding an integer
    /// outside ±(2^53 − 1) — send large ids as strings.
    pub fn sign_tools_call(&self, name: &str, arguments: &serde_json::Value) -> Result<(ClientSignature, ClientNonce), UnsafeInteger> {
        let (op, res, d) = door_binding_mcp(name, arguments)?;
        Ok(self.sign(&op, &res, &d))
    }

    /// Sign an answer to the grant request `request` held by `agent`, addressed to the node `node` (its id, as
    /// `GET /health` reports it): `decision` is `issue` (with `ttl_secs`), `refuse` or `revoke` (with `reason`).
    /// Send the result as the decision body's `signed` field (identity-and-lifecycle I3).
    #[allow(clippy::too_many_arguments)]
    ///
    /// This names nothing of what the signer saw, and a gateway after identity-and-lifecycle I7-S refuses such an
    /// issue or refusal by default (`decision_names_nothing`): use [`Self::sign_grant_decision_naming`] for those; a
    /// revocation names no block.
    pub fn sign_grant_decision(&self, node: &str, agent: &str, request: &str, decision: &str, ttl_secs: Option<u64>, reason: Option<&str>) -> super::grant_decision::SignedDecision {
        super::grant_decision::sign_with(&self.key, self.fleet, &self.principal, node, agent, request, decision, ttl_secs, reason, mycelium_core::sim_seam::wall_now_ms(), None, None)
    }

    /// Sign an issue or refusal of the request `record` names — a row of `GET /gateway/grants/pending` or a
    /// `grant_request` event — **naming what this signer saw** (identity-and-lifecycle I7-S): its holder, id, tool,
    /// resource, arguments digest and expiry, under the grade `service`. `None` when the record lacks one of them.
    pub fn sign_grant_decision_naming(&self, node: &str, record: &serde_json::Value, decision: &str, ttl_secs: Option<u64>, reason: Option<&str>) -> Option<super::grant_decision::SignedDecision> {
        let shown = super::grant_decision::Shown::from_record(record)?;
        let (agent, request) = (record["agent"].as_str()?, record["request"].as_str()?);
        Some(super::grant_decision::sign_with(&self.key, self.fleet, &self.principal, node, agent, request, decision, ttl_secs, reason, mycelium_core::sim_seam::wall_now_ms(), Some(super::grant_decision::GRADE_SERVICE), Some(&shown)))
    }

    /// Prove possession of `grant`, held by this signer's principal, for one call: what a presented mandate carries beside it
    /// ([`PresentedMandate`](crate::PresentedMandate)). `request` is
    /// [`possession_request`](crate::possession_request)`(operation, resource, arguments_digest)`.
    pub fn prove_possession(&self, grant: &crate::mandate::Mandate, request: &[u8]) -> sig::Signature {
        crate::mandate::grant::prove_possession(grant, request, &self.key, self.fleet).expect("an Ed25519 key signs")
    }

    /// `{"cs": …, "cn": …}`, to merge into `params._meta`.
    pub fn meta(signed: &(ClientSignature, ClientNonce)) -> serde_json::Value {
        serde_json::json!({ "cs": signed.0, "cn": signed.1 })
    }
}

/// Added to the refusal of a signature or a decision with no `f`, which is what 2.x and its SDKs send.
#[cfg(feature = "gateway")]
pub(crate) const SIGNED_FOR_NO_FLEET: &str = ". It names no fleet, as a signature made for Mycelium 2.x does not: sign with mycelium-py or \
     mycelium-ts 1.0 or later, for the fleet whose id `mycelium tls issue` wrote beside the certificate (docs/guide/deprecations.md §281)";

#[cfg(feature = "gateway")]
/// `cs` and `cn` from a request's `params._meta`: both or neither. `Err` names what is malformed.
pub(crate) fn from_params(params: &serde_json::Value) -> Result<Option<(ClientSignature, ClientNonce)>, String> {
    let meta = params.get("_meta");
    let cs = meta.and_then(|m| m.get("cs")).filter(|v| !v.is_null());
    let cn = meta.and_then(|m| m.get("cn")).filter(|v| !v.is_null());
    match (cs, cn) {
        (None, None) => Ok(None),
        (Some(cs), Some(cn)) => {
            let of_2_x = if cs.get("f").is_none() { SIGNED_FOR_NO_FLEET } else { "" };
            let cs: ClientSignature = serde_json::from_value(cs.clone()).map_err(|e| format!("_meta.cs: {e}{of_2_x}"))?;
            let cn: ClientNonce = serde_json::from_value(cn.clone()).map_err(|e| format!("_meta.cn: {e}"))?;
            if cn.instance().is_none() {
                return Err("_meta.cn.i: 16 lowercase hex digits".into());
            }
            Ok(Some((cs, cn)))
        }
        _ => Err("_meta.cs and _meta.cn travel together".into()),
    }
}

/// A verified client signature, as the provider read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientSigned {
    /// The client certificate's key that signed (the principal's current key when verified).
    pub key: [u8; 32],
    /// The client's issue time (ms).
    pub issued_at_ms: u64,
    /// The process's instance id.
    pub instance: u64,
    /// The process's counter.
    pub counter: u64,
}

#[cfg(feature = "tls")]
/// Why a client signature was refused (each denies; `verify` maps it to a `CallerError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClientSigRefusal {
    /// `f` is no fleet's id, `k` no key, `sig` no signature a record carries, or `i` no instance id.
    Malformed,
    /// Signed for another fleet, by `f`.
    WrongFleet,
    /// The provider cannot read the operation, resource or arguments of this kind, so it cannot check the binding.
    Unbound,
    /// The arguments hold an integer outside ±(2^53 − 1), which the canonical form cannot bind exactly.
    UnsafeInteger,
    /// The signature does not verify over this call's operation, resource and arguments.
    BadSignature,
    /// `k` has no verified certificate under the principal here: never issued, another fleet's, or issued so recently
    /// that its record has not reached this node yet — **retriable** while the record travels.
    KeyUnknown,
    /// `k` is a superseded key: a newer certificate for the principal has been read here. Final.
    KeySuperseded,
    /// The issue time is outside the caller envelope's window: a clock skewed past the drift bound, or a held call.
    /// Built by the gateway's door only (the provider answers `CallerError::Stale`).
    #[cfg_attr(not(feature = "gateway"), allow(dead_code))]
    Stale,
    /// This node has no identity (`[tls]` unset in a build with `tls`), so it holds no CA anchor and judges no client
    /// certificate: the signature cannot be checked here, rather than its key being unknown (#745's review).
    Unverifiable,
}

#[cfg(feature = "tls")]
impl ClientSigRefusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Malformed => "client_signature_malformed",
            Self::WrongFleet => "client_signature_wrong_fleet",
            Self::Unbound => "client_signature_unbound",
            Self::UnsafeInteger => "client_signature_unsafe_integer",
            Self::BadSignature => "client_signature_invalid",
            Self::KeyUnknown => "client_key_unknown",
            Self::KeySuperseded => "client_key_superseded",
            Self::Stale => "stale",
            Self::Unverifiable => "client_signature_unverifiable",
        }
    }
}

#[cfg(feature = "tls")]
/// The operation, resource and arguments digest a provider acts on for a request of `kind`, read from its payload
/// (and, for a skill, the envelope's resource claim, which names the skill): `None` for a kind whose binding this
/// tree does not read.
pub(crate) fn binding_of(kind: &str, payload: &[u8], resource_claim: Option<&str>) -> Result<(String, String, [u8; 32]), ClientSigRefusal> {
    let unbound = ClientSigRefusal::Unbound;
    if kind == crate::signal::signal_kind::MCP_INVOKE {
        let v: serde_json::Value = serde_json::from_slice(payload).map_err(|_| unbound)?;
        let name = v["params"]["name"].as_str().ok_or(unbound)?;
        // The arguments the provider decides on and hands the tool (`mcp::decided_arguments`: `{}` for a call with no
        // `arguments` member), so what is signed is what is decided and handed (#788's confirm round, N1).
        let (op, res, d) = door_binding_mcp(name, &super::mcp::decided_arguments(&v)).map_err(|_| ClientSigRefusal::UnsafeInteger)?;
        // The envelope's claim, where present, must name the same tool.
        // The claim is `{resource}@{provider}`: the provider is after the **last** `@`, so a name holding one still binds
        // (#745's review).
        if resource_claim.is_some_and(|r| r.rsplit_once('@').map_or(r, |(head, _)| head) != res.as_str()) {
            return Err(unbound);
        }
        return Ok((op, res, d));
    }
    if kind == "skill.invoke" {
        let skill = resource_claim.map(|r| r.rsplit_once('@').map_or(r, |(head, _)| head)).and_then(|r| r.strip_prefix("skill:")).ok_or(unbound)?;
        let text = std::str::from_utf8(payload).map_err(|_| unbound)?;
        return Ok(door_binding_a2a(skill, text));
    }
    Err(unbound)
}

/// Check `cs`/`cn` for a call made as `principal`: the binding read from the request, the signature, and the key's
/// standing. The issue time's window and the replay window are checked by the caller.
#[cfg(feature = "tls")]
pub(crate) fn check(
    ctx: &super::TaskCtx,
    principal: &str,
    kind: &str,
    payload: &[u8],
    resource_claim: Option<&str>,
    cs: &ClientSignature,
    cn: &ClientNonce,
) -> Result<ClientSigned, ClientSigRefusal> {
    let binding = binding_of(kind, payload, resource_claim)?;
    check_bound(ctx, principal, &binding, cs, cn)
}

/// [`check`] over a binding already read: the signature over it, then the key's standing.
#[cfg(feature = "tls")]
fn check_bound(ctx: &super::TaskCtx, principal: &str, binding: &(String, String, [u8; 32]), cs: &ClientSignature, cn: &ClientNonce) -> Result<ClientSigned, ClientSigRefusal> {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let key: [u8; 32] = b64.decode(&cs.k).ok().and_then(|v| v.try_into().ok()).ok_or(ClientSigRefusal::Malformed)?;
    let carried = sig::Signature::from_base64(&cs.sig).map_err(|_| ClientSigRefusal::Malformed)?;
    let instance = cn.instance().ok_or(ClientSigRefusal::Malformed)?;
    let named = cs.f.parse::<sig::FleetId>().map_err(|_| ClientSigRefusal::Malformed)?;
    let Some(tls) = ctx.tls.get() else { return Err(ClientSigRefusal::Unverifiable) };
    if named != tls.fleet() {
        return Err(ClientSigRefusal::WrongFleet);
    }
    let public = ctx.sig_keys.ed25519(&key).ok_or(ClientSigRefusal::Malformed)?;
    let (op, res, d) = binding;
    let payload = client_signature_payload(principal, op, res, d, cn.t, instance, cn.c);
    sig::verify(&sig::domain::CALL_CLIENT, tls.fleet(), &[public], &payload, &carried).map_err(|_| ClientSigRefusal::BadSignature)?;
    // After the signature, so a forgery answers as one.
    match super::client_cert::client_key_standing(ctx, principal, &key) {
        super::client_cert::ClientKeyStanding::Current => {}
        super::client_cert::ClientKeyStanding::Superseded => return Err(ClientSigRefusal::KeySuperseded),
        _ => return Err(ClientSigRefusal::KeyUnknown),
    }
    Ok(ClientSigned { key, issued_at_ms: cn.t, instance, counter: cn.c })
}

/// **The door's own check of `cs`, before it claims a grant's use** (identity-and-lifecycle I1, #744's review): the
/// signature over the door's binding — [`door_binding_mcp`] or [`door_binding_a2a`], what the provider will bind — and
/// the key's standing ([`client_key_standing`](super::client_cert::client_key_standing)). Not `cn`: the replay window is
/// the provider's, which checks everything again at its receive boundary. A call this refuses never reaches the
/// preflight, so a grant it presents is not spent. `None` principal (an unauthenticated caller): nothing to bind the
/// signature to here, and the provider decides.
#[cfg(all(feature = "gateway", feature = "tls"))]
pub(crate) fn check_at_door(
    ctx: &super::TaskCtx,
    principal: Option<&str>,
    binding: Result<(String, String, [u8; 32]), UnsafeInteger>,
    signed: &(ClientSignature, ClientNonce),
) -> Result<(), ClientSigRefusal> {
    let Some(principal) = principal else { return Ok(()) };
    let binding = binding.map_err(|_| ClientSigRefusal::UnsafeInteger)?;
    let checked = check_bound(ctx, principal, &binding, &signed.0, &signed.1)?;
    // The issue time on the provider's window: a skewed clock is refused here, before a grant is spent.
    if !super::gateway_caller::client_issue_time_fresh(ctx, checked.issued_at_ms, ctx.hlc.moment()) {
        return Err(ClientSigRefusal::Stale);
    }
    Ok(())
}

#[cfg(feature = "tls")]
/// One instance's `(t, c)` entries inside the freshness window, and the floor an eviction left.
#[derive(Default)]
struct InstanceWindow {
    seen: std::collections::BTreeSet<(u64, u64)>,
    floor: Option<(u64, u64)>,
}

#[cfg(feature = "tls")]
/// One principal's client keys, each with its instances and their windows, behind one leaf lock (lock-order row 76).
type PrincipalWindow = std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<[u8; 32], std::collections::HashMap<u64, InstanceWindow>>>>;

#[cfg(feature = "tls")]
/// Every client principal's recent `cn`s, as one provider has received them: keyed by principal, then by key, then by
/// instance, each instance with **its own** eviction-only floor — a floor over `(t, instance, counter)` would order
/// honest processes by their random id. The window's rule is the caller envelope's: a delayed `cn` inside the window
/// is admitted, so a gateway reordering two honest calls trips nothing; one is refused only when seen before, at or
/// below its instance's floor (raised past [`CLIENT_WINDOW_PER_INSTANCE`] later ones), or past the freshness horizon
/// (refused before this, by `verify`). **In memory only**: a provider that restarts forgets every `cn`, so a call
/// captured before the restart replays once after it, inside the freshness window (stated).
///
/// Bounded: a principal enters only through a signature by its current key, and each admission drops the principal's
/// keys that are neither the signing key nor its current one — so a principal holds its current key's windows, and
/// briefly a racing predecessor's (#742's review, item 7).
#[derive(Default)]
pub(crate) struct ClientReplayWindows {
    by_principal: papaya::HashMap<String, PrincipalWindow>,
    /// `cn`s dropped as replays. `GET /stats` `client_signatures_replayed`.
    pub(crate) replayed: AtomicU64,
    /// New instances refused because the key already had [`CLIENT_INSTANCES_PER_KEY`] inside the window.
    /// `GET /stats` `client_instances_refused`.
    pub(crate) instances_refused: AtomicU64,
}

#[cfg(feature = "tls")]
/// Why a `cn` was not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClientReplay {
    /// Seen before, or at or below its instance's floor: a replay, dropped unanswered.
    Replayed,
    /// The key already has [`CLIENT_INSTANCES_PER_KEY`] instances inside the window: not a replay, refused with an
    /// answer (`client_instances_exhausted`) so a signer that draws an instance per invocation is told, not left to
    /// time out.
    TooManyInstances,
}

#[cfg(feature = "tls")]
impl ClientReplayWindows {
    /// Admit `signed` for `principal` once, at `horizon` (entries issued before it are forgotten: `verify` refuses
    /// them as stale). `current` is the principal's current key as this node reads it now.
    pub(crate) fn admit(&self, principal: &str, signed: &ClientSigned, current: Option<[u8; 32]>, horizon: impl Into<crate::mandate::Moment>) -> Result<(), ClientReplay> {
        let horizon = horizon.into();
        // Issued before the horizon; after a leap of the clock also what was issued since and is (`Moment::may_forget`), for a key's instances are capped.
        let stale = |t: u64| t < horizon.forget_ms || horizon.since_leap().iter().any(|(from, to)| (from..to).contains(&&t));
        let window = std::sync::Arc::clone(self.by_principal.pin().get_or_insert_with(principal.to_string(), Default::default));
        let mut keys = window.lock();
        keys.retain(|k, instances| {
            instances.retain(|_, iw| {
                while let Some(old) = iw.seen.first().filter(|e| stale(e.0)).or_else(|| horizon.since_leap().into_iter().find_map(|(from, to)| iw.seen.range((from, 0)..).next().filter(|e| e.0 < to))).copied() {
                    iw.seen.remove(&old);
                }
                if iw.floor.is_some_and(|(t, _)| stale(t)) {
                    iw.floor = None;
                }
                !iw.seen.is_empty() || iw.floor.is_some()
            });
            *k == signed.key || (Some(*k) == current && !instances.is_empty())
        });
        let w = keys.entry(signed.key).or_default();
        if !w.contains_key(&signed.instance) && w.len() >= CLIENT_INSTANCES_PER_KEY {
            self.instances_refused.fetch_add(1, Ordering::Relaxed);
            return Err(ClientReplay::TooManyInstances);
        }
        let iw = w.entry(signed.instance).or_default();
        let key = (signed.issued_at_ms, signed.counter);
        if iw.floor.is_some_and(|f| key <= f) || !iw.seen.insert(key) {
            self.replayed.fetch_add(1, Ordering::Relaxed);
            return Err(ClientReplay::Replayed);
        }
        if iw.seen.len() > CLIENT_WINDOW_PER_INSTANCE
            && let Some(oldest) = iw.seen.pop_first()
        {
            iw.floor = Some(iw.floor.map_or(oldest, |f| f.max(oldest)));
        }
        Ok(())
    }

    /// How many keys `principal` holds windows for (tests).
    #[cfg(test)]
    pub(crate) fn keys_held(&self, principal: &str) -> usize {
        self.by_principal.pin().get(principal).map_or(0, |w| w.lock().len())
    }
}

#[cfg(feature = "tls")]
/// Calls made through a gateway door by a principal with a client certificate on record, carrying no `cs`, per door
/// kind (`tools/call`, `skill.invoke`): **refused** and counted (identity-and-lifecycle §9 O3, `deprecations.md`
/// §242; counted and served from 2.40.0, §87). `/stats` names these `…_unsigned_refused`; the window's
/// `gateway_actions_unsigned` and `provider_actions_unsigned` stay at zero, as §40 kept row F's.
#[derive(Default)]
pub(crate) struct UnsignedActions {
    /// At the gateway's doors — they exist only with `gateway` (a `tls` build without it, such as `mycelium-wiki`'s
    /// `execution-authority`, counts only at the provider).
    #[cfg(feature = "gateway")]
    pub(crate) tools_call: AtomicU64,
    #[cfg(feature = "gateway")]
    pub(crate) skill_invoke: AtomicU64,
    /// Grant decisions answered naming nothing of what their decider saw, admitted only under
    /// `gateway_accept_unnamed_decisions` (identity-and-lifecycle I7-S, D2; `deprecations.md` §123).
    #[cfg(feature = "gateway")]
    pub(crate) decisions_unnamed: AtomicU64,
    /// Grant decisions refused because what they name is not the request record this node holds — the record
    /// rewritten after the decider read it, or a decision sent for another request (I7-S, `decision_names_another_request`).
    #[cfg(feature = "gateway")]
    pub(crate) decisions_naming_another: AtomicU64,
    /// Issues refused because the request record's shown arguments hash to no RFC 8785 digest it names — a request
    /// recorded under the pre-I3 digest (identity-and-lifecycle §9 O5, `deprecations.md` §241), or arguments rewritten
    /// under the digest: the record is read as not issuable, and counted.
    #[cfg(feature = "gateway")]
    pub(crate) issues_arguments_unverified: AtomicU64,
    /// The same, refused where the call would run: a provider receiving an unsigned `mcp.invoke` or `skill.invoke` for a
    /// principal whose certificate it holds — what a gateway that strips `cs`, or one that predates the door's refusal,
    /// sends (#742's review, item 4; refused since §9 O3).
    pub(crate) at_provider: AtomicU64,
}

#[cfg(feature = "tls")]
impl UnsignedActions {
    /// Count one refused at a gateway door, for `kind`.
    #[cfg(feature = "gateway")]
    pub(crate) fn note(&self, kind: &'static str) {
        match kind {
            "tools/call" => self.tools_call.fetch_add(1, Ordering::Relaxed),
            _ => self.skill_invoke.fetch_add(1, Ordering::Relaxed),
        };
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_actions_unsigned_refused_total", "kind" => kind).increment(1);
        tracing::warn!(kind, "refused: a call from a principal with a client certificate on record carried no client signature (cs)");
    }

    /// Count one grant decision answered naming nothing of what its decider saw (I7-S, D2), under the opt-out.
    #[cfg(feature = "gateway")]
    pub(crate) fn note_unnamed(&self, decision: &'static str) {
        self.decisions_unnamed.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_decisions_unnamed_total", "decision" => decision).increment(1);
        tracing::warn!(decision, "a grant decision naming nothing of what its decider saw was answered under gateway_accept_unnamed_decisions (one release; deprecations.md §123)");
    }

    /// Count one grant decision refused because the block it names differs from this node's record in `field`.
    #[cfg(feature = "gateway")]
    pub(crate) fn note_naming_another(&self, field: &'static str) {
        self.decisions_naming_another.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_decisions_mismatched_total", "field" => field).increment(1);
        tracing::warn!(field, "a grant decision names another request than the record this node holds: refused");
    }

    /// Count one issue refused `arguments_unverified`: the request record's shown arguments hash to no RFC 8785 digest
    /// it names (identity-and-lifecycle §9 O5, `deprecations.md` §241).
    #[cfg(feature = "gateway")]
    pub(crate) fn note_issue_arguments_unverified(&self) {
        self.issues_arguments_unverified.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_gateway_issues_arguments_unverified_total").increment(1);
        tracing::warn!("a grant issue was refused: the request record's arguments hash to no RFC 8785 digest it names (a pre-I3 request, or arguments rewritten under the digest)");
    }

    /// Count one refused at this provider.
    pub(crate) fn note_at_provider(&self, kind: &str) {
        self.at_provider.fetch_add(1, Ordering::Relaxed);
        #[cfg(feature = "metrics")]
        metrics::counter!("mycelium_provider_actions_unsigned_refused_total", "kind" => kind.to_string()).increment(1);
        let _ = kind;
    }
}

/// What a gateway door decided about a call's `cs`/`cn` before dispatching it.
#[cfg(feature = "gateway")]
pub(crate) enum AtDoor {
    /// Dispatch, carrying the client's signature when it sent one.
    Proceed(Option<(ClientSignature, ClientNonce)>),
    /// Refuse: a JSON-RPC `-32602` with this reason and message.
    Refuse { reason: &'static str, message: String },
}

/// Why an unsigned call from a principal with a client certificate on record is refused, at a gateway door and at the
/// provider (identity-and-lifecycle §9 O3).
#[cfg(feature = "tls")]
pub(crate) const CLIENT_SIGNATURE_REQUIRED: &str = "client_signature_required";

/// The door's part (identity-and-lifecycle I1): read `cs`/`cn` from `params._meta` (both or neither); refuse a signed
/// call at a gateway without `gateway_identity_issuer` — its principals are then qualified by the node id, which no
/// client certificate can name, so the signature could never be the principal's — and refuse an unsigned call from a
/// principal with a client certificate on record, counting it as `kind` (§9 O3; counted and served from 2.40.0 until
/// then, `deprecations.md` §87). A principal with no certificate on record calls unsigned as before.
#[cfg(feature = "gateway")]
pub(crate) fn at_door(ctx: &super::TaskCtx, principal: Option<&str>, params: &serde_json::Value, kind: &'static str) -> AtDoor {
    match from_params(params) {
        Err(why) => AtDoor::Refuse { reason: "request_malformed", message: format!("request malformed: {why}") },
        Ok(Some(_)) if ctx.config.gateway_identity_issuer.is_none() => AtDoor::Refuse {
            reason: "gateway_identity_issuer_unset",
            message: "a client-signed call needs this gateway's gateway_identity_issuer set: without it principals are \
                      qualified by the node id, which no client certificate names"
                .into(),
        },
        Ok(Some(signed)) => AtDoor::Proceed(Some(signed)),
        Ok(None) => {
            #[cfg(feature = "tls")]
            if let Some(p) = principal
                && ctx.client_certs.mark(p).is_some()
            {
                ctx.unsigned_actions.note(kind);
                return AtDoor::Refuse {
                    reason: CLIENT_SIGNATURE_REQUIRED,
                    message: format!(
                        "the client's signature on this call was refused: {CLIENT_SIGNATURE_REQUIRED} — {p} has a client \
                         certificate on record, so its calls must carry its signature (params._meta.cs and cn)"
                    ),
                };
            }
            #[cfg(not(feature = "tls"))]
            let _ = (principal, kind);
            AtDoor::Proceed(None)
        }
    }
}

/// Does `params._meta` carry `cs` or `cn`? A door that binds no client signature (the LLM doors) refuses such a call
/// rather than drop the signature silently (#742's review, item 4).
#[cfg(feature = "llm")]
pub(crate) fn carries_client_signature(params: &serde_json::Value) -> bool {
    params.get("_meta").is_some_and(|m| m.get("cs").is_some_and(|v| !v.is_null()) || m.get("cn").is_some_and(|v| !v.is_null()))
}

#[cfg(test)]
mod float_parse_tests {
    /// A JSON number is parsed to the nearest double, as Rust's `str::parse`, Python and ECMAScript read it, so an RFC
    /// 8785 digest an SDK computed over it is reproduced here. Without serde_json's `float_roundtrip` this decimal
    /// reads as 0x40f75f04783120e6 (one ulp low; JCS then writes `95728.2793437276`). This test guards only together
    /// with `scripts/check-serde-float-roundtrip.sh`: the dev-dependency `jsonschema` turns the feature on in every
    /// test build, so it passes whether or not a shipped build has it; the script reads the shipped graph.
    #[test]
    fn serde_json_parses_floats_to_the_nearest_double() {
        let text = "95728.27934372761";
        let parsed: f64 = serde_json::from_str(text).unwrap();
        assert_eq!(parsed.to_bits(), 0x40f7_5f04_7831_20e7);
        assert_eq!(parsed.to_bits(), text.parse::<f64>().unwrap().to_bits());
        let args: serde_json::Value = serde_json::from_str(r#"{"price":95728.27934372761}"#).unwrap();
        assert_eq!(super::canonical_json(&args), r#"{"price":95728.27934372761}"#, "the vector's digest case");
    }
}

/// The exported canonical form (#933), in the default build (`client_sig_tests` needs `tls` and `gateway`).
#[cfg(test)]
mod canonical_json_tests {
    use super::{canonical_json, canonical_json_exact, UnsafeInteger};
    use serde_json::json;

    /// **Where RFC 8785 and `serde_json` write a value differently** — the bytes a signature over each form covers. Not
    /// only large floats: an integral float (`2.0`, `1e15`) and unsorted nested keys too.
    #[test]
    fn the_canonical_form_differs_from_serde_json_where_it_should() {
        for (v, jcs, serde) in [
            (json!(2.0), "2", "2.0"),
            (json!(1e15), "1000000000000000", "1000000000000000.0"),
            (json!(1e16), "10000000000000000", "1e+16"),
            (json!(6.022e23), "6.022e+23", "6.022e+23"),
            (json!(0.00001), "0.00001", "0.00001"),
            (json!(1e-7), "1e-7", "1e-7"),
            (json!(9007199254740993u64), "9007199254740992", "9007199254740993"),
        ] {
            assert_eq!(canonical_json(&v), jcs, "the JCS form of {v}");
            assert_eq!(serde_json::to_string(&v).unwrap(), serde, "the serde_json form of {v}");
        }
        let nested = json!({"z": {"b": 2.0, "a": [1e16, {"y": 1, "x": "\u{e000}"}]}, "a": null});
        assert_eq!(canonical_json(&nested), "{\"a\":null,\"z\":{\"a\":[10000000000000000,{\"x\":\"\u{e000}\",\"y\":1}],\"b\":2}}");
    }

    /// **The exact form refuses an integer literal it would round, and only that** (#933): a float of any magnitude is
    /// written distinctly and stays signable.
    #[test]
    fn the_exact_form_refuses_an_integer_literal_beyond_2_pow_53() {
        assert_eq!(canonical_json_exact(&json!({"id": 9007199254740993u64})), Err(UnsafeInteger));
        assert_eq!(canonical_json_exact(&json!([-9007199254740993i64])), Err(UnsafeInteger));
        assert_eq!(canonical_json_exact(&json!({"max": u64::MAX})), Err(UnsafeInteger));
        assert_eq!(canonical_json_exact(&json!({"id": 9007199254740991u64})).as_deref(), Ok("{\"id\":9007199254740991}"));
        assert_eq!(canonical_json_exact(&json!({"big": 1e16, "max": 1e308})).as_deref(), Ok("{\"big\":10000000000000000,\"max\":1e+308}"));
    }

    /// RFC 8785 orders members by UTF-16 code units, `serde_json`'s map by UTF-8 bytes: they disagree only for a key
    /// outside the BMP against one in U+E000–U+FFFF. Pinned, so a change of either order is seen here.
    #[test]
    fn members_are_ordered_by_utf16_code_units() {
        let v = json!({"\u{1f600}": 1, "\u{ff61}": 2});
        assert_eq!(canonical_json(&v), "{\"\u{1f600}\":1,\"\u{ff61}\":2}");
        assert_eq!(serde_json::to_string(&v).unwrap(), "{\"\u{ff61}\":2,\"\u{1f600}\":1}");
    }
}
