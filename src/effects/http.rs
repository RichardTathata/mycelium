//! An HTTP destination of the reference shape (adopter-surface X5): `POST {prefix}/effects` with
//! `Idempotency-Key` and `Content-Hash` headers sends an effect; `GET {prefix}/effects/{key}` is the
//! reconciliation probe. One connection per call, a bounded wait, **no redirect followed** — a redirect is
//! a destination the allow-list did not gate (realignment repairs R3), so this client treats one as a
//! failed answer rather than a place to go.
//!
//! This is the *mock-grade* reference, the shape a real provider adapter takes, written over the
//! standard library's TCP so the contract pulls no HTTP client in; its test harness loses responses on
//! demand, which is how the unknown path is exercised. It is not a production HTTP client:
//! `docs/operations/what-is-proven.md` lists what stands where a provider would.
//!
//! The wire: a `200` whose body is `fresh` or `replayed` is a commit; `409` with body
//! `conflict <committed-hash-hex>` is [`EffectRefusal::Conflict`]; any other status is
//! [`EffectRefusal::Failed`]; a connection that times out or closes before a status line is
//! [`EffectRefusal::DeliveryUnknown`]. A probe's `200` body is `done` or `not_done`; anything else is
//! [`ProbeAnswer::Unknown`].

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use super::external::{ExternalDestination, IdempotencyKey, ProbeAnswer};
use super::{Effect, EffectRefusal};
use crate::{DedupOutcome, DestinationCommit};

/// The HTTP destination.
pub struct HttpDestination {
    identity: String,
    host: String,
    port: u16,
    prefix: String,
    timeout: Duration,
}

impl HttpDestination {
    /// A destination at `host:port`, its routes under `prefix` (may be empty), every call bounded by
    /// `timeout`. `identity` is what every receipt names, and `host` is what the egress gate reads.
    pub fn new(identity: impl Into<String>, host: impl Into<String>, port: u16, prefix: impl Into<String>, timeout: Duration) -> Self {
        Self { identity: identity.into(), host: host.into(), port, prefix: prefix.into(), timeout }
    }

    fn request(&self, head: &str, body: &[u8]) -> Result<(u16, Vec<u8>), EffectRefusal> {
        let addr = (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map_err(|e| EffectRefusal::Failed(format!("{}:{} does not resolve: {e}", self.host, self.port)))?
            .next()
            .ok_or_else(|| EffectRefusal::Failed(format!("{}:{} resolves to nothing", self.host, self.port)))?;
        #[cfg(all(test, target_os = "linux"))]
        let dialled = if tests::DIAL_FROM_OWN_PORT.load(std::sync::atomic::Ordering::SeqCst) == u32::from(self.port) {
            tests::dial_from_own_address(addr, self.timeout)
        } else {
            TcpStream::connect_timeout(&addr, self.timeout)
        };
        #[cfg(not(all(test, target_os = "linux")))]
        let dialled = TcpStream::connect_timeout(&addr, self.timeout);
        let stream = dialled.map_err(|e| EffectRefusal::Failed(format!("connect: {e}")))?;
        // #895: a destination on this host whose port is closed can be "reached" by a socket connected to itself. Nothing
        // was written, so nothing acted: *failed*, the socket reset to release the port, the reason in the refusal.
        let mut stream = mycelium_core::self_connect::check(stream).map_err(|e| EffectRefusal::Failed(format!("connect: {e}")))?;
        stream.set_read_timeout(Some(self.timeout)).map_err(|e| EffectRefusal::Failed(e.to_string()))?;
        stream.set_write_timeout(Some(self.timeout)).map_err(|e| EffectRefusal::Failed(e.to_string()))?;
        // A write that fails leaves the destination without a complete request, so nothing acts on it: *failed*,
        // not unknown. (A late `EPIPE` after a fully written small request is the residual: the kernel reported
        // the write done, the peer closed after reading it; the next read answers *unknown*, as it should.)
        if let Err(e) = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body)) {
            return Err(EffectRefusal::Failed(format!("write: {e}")));
        }
        // Written: from here the destination may act, so a failure to read an answer is *unknown*.
        let mut raw = Vec::new();
        if stream.read_to_end(&mut raw).is_err() && raw.is_empty() {
            return Err(EffectRefusal::DeliveryUnknown);
        }
        let text = String::from_utf8_lossy(&raw).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            return Err(EffectRefusal::DeliveryUnknown);
        };
        let status: u16 = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or(EffectRefusal::DeliveryUnknown)?;
        Ok((status, body.trim().as_bytes().to_vec()))
    }
}

/// A key goes into a header and a request line: a control character or a space in it would be header
/// injection or a broken request, so it is refused before anything is written.
fn key_is_wire_safe(key: &IdempotencyKey) -> Result<(), EffectRefusal> {
    let text = key.to_string();
    if text.chars().any(|c| c.is_control() || c == ' ') {
        return Err(EffectRefusal::Failed(format!("the idempotency key {text:?} carries a control character or a space; refused before the request")));
    }
    Ok(())
}

impl ExternalDestination for HttpDestination {
    fn identity(&self) -> &str {
        &self.identity
    }
    fn dedup_scope(&self) -> &str {
        &self.identity
    }
    fn host(&self) -> Option<&str> {
        Some(&self.host)
    }

    fn send(&self, key: &IdempotencyKey, effect: &Effect) -> Result<DestinationCommit, EffectRefusal> {
        key_is_wire_safe(key)?;
        let head = format!(
            "POST {}/effects HTTP/1.1\r\nHost: {}\r\nIdempotency-Key: {key}\r\nContent-Hash: {:016x}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.prefix,
            self.host,
            effect.content_hash,
            effect.payload.len()
        );
        let (status, body) = self.request(&head, &effect.payload)?;
        let body = String::from_utf8_lossy(&body).into_owned();
        match status {
            200 => Ok(DestinationCommit::new(&self.identity, if body == "replayed" { DedupOutcome::Replayed } else { DedupOutcome::Fresh })),
            409 => Err(EffectRefusal::Conflict {
                operation_id: effect.operation_id.clone(),
                committed_hash: body.strip_prefix("conflict ").and_then(|h| u64::from_str_radix(h.trim(), 16).ok()).unwrap_or(0),
                presented_hash: effect.content_hash,
            }),
            // A redirect is not followed: the allow-list gated this host, not the next one.
            300..=399 => Err(EffectRefusal::Failed(format!("the destination redirected ({status}); a redirect is not followed"))),
            _ => Err(EffectRefusal::Failed(format!("the destination answered {status}: {body}"))),
        }
    }

    fn observe(&self, key: &IdempotencyKey) -> ProbeAnswer {
        if key_is_wire_safe(key).is_err() {
            return ProbeAnswer::Unknown;
        }
        let head = format!("GET {}/effects/{key} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n", self.prefix, self.host);
        match self.request(&head, b"") {
            Ok((200, body)) => match body.as_slice() {
                b"done" => ProbeAnswer::Done,
                b"not_done" => ProbeAnswer::NotDone,
                _ => ProbeAnswer::Unknown,
            },
            _ => ProbeAnswer::Unknown,
        }
    }
}

/// Linux only: the hook and test need a socket bound to its own destination, which macOS refuses (`EINVAL`).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// **Test-only (Linux):** the one destination port whose dial binds its socket to the destination's own address
    /// before it connects — a certain self-connect, where the kernel picks that source port by chance (#895). 0 = none.
    pub(super) static DIAL_FROM_OWN_PORT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    pub(super) fn dial_from_own_address(addr: std::net::SocketAddr, timeout: Duration) -> std::io::Result<TcpStream> {
        let s = socket2::Socket::new(socket2::Domain::for_address(addr), socket2::Type::STREAM, None)?;
        s.bind(&addr.into())?;
        s.connect_timeout(&addr.into(), timeout)?;
        Ok(s.into())
    }

    /// #895: a destination on this host whose port is closed, "reached" by a socket connected to itself, is refused
    /// before a byte is written — `Failed`, naming the self-connect — and the port is free at once. Linux only (macOS
    /// refuses the connect with `EINVAL`). Seen failing first with the check removed: the request was written into the
    /// socket, read back as the answer, and came out `DeliveryUnknown`.
    #[test]
    fn a_self_connected_dial_is_refused_as_failed_before_anything_is_written() {
        // A port nothing listens on: the destination is down.
        let port = crate::test_util::alloc_port();
        DIAL_FROM_OWN_PORT.store(u32::from(port), std::sync::atomic::Ordering::SeqCst);
        let d = HttpDestination::new("dest", "127.0.0.1", port, "", Duration::from_secs(2));
        let r = d.request("GET /effects/k HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n", b"");
        DIAL_FROM_OWN_PORT.store(0, std::sync::atomic::Ordering::SeqCst);
        match r {
            Err(EffectRefusal::Failed(why)) => assert!(why.contains("self-connect"), "{why}"),
            other => panic!("a self-connected dial must be refused as failed, before anything is written: {other:?}"),
        }
        // Released with a reset: the destination can bind its port again at once.
        let l = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        l.set_reuse_address(true).unwrap();
        l.bind(&std::net::SocketAddr::from(([127, 0, 0, 1], port)).into()).expect("the port is free after the refusal");
    }
}
