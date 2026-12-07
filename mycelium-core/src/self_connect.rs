//! **A dial that reached itself is refused** (#895).
//!
//! On Linux, a connect to a **closed** port on this host can return a socket connected to itself: the kernel picks an
//! ephemeral source port, and when that port is the destination port, TCP's simultaneous open joins the socket to
//! itself. The connect succeeds, and nothing listens. While the socket is open it holds `ip:port` (without
//! `SO_REUSEADDR`), so the process meant to listen there cannot bind it, even with `SO_REUSEADDR` set: a peer that is
//! down cannot come back on its own port. A peer writer reconnects to a down peer indefinitely, so the chance of one
//! such dial is small per attempt and not small over a node's life; and the writer would keep the socket, because a
//! socket it can write to looks live.
//!
//! **Who promises what.** A node can promise only about its own sockets: it cannot promise that a peer is listening,
//! or that the kernel will not choose a colliding source port. What it can promise is that it will not *keep* a socket
//! whose two ends are one address. Such a socket is never a connection to the peer the dial named, so this node
//! closes it at once with a reset (which frees the port), reports the dial as failed, and counts it where the caller keeps its
//! counts. The test needs nothing from the peer, the kernel or the network: both addresses belong to the socket in
//! hand, so it holds for every dial site, whatever protocol runs over it.
//!
//! The dial sites that own their socket pass it through [`check`] after the connect and before any byte is written: the peer
//! writer and its control lane ([`crate::writer`]), the effects HTTP destination and the activation egress proxy's
//! `CONNECT` upstream. The HTTP clients built on `reqwest` do not see their sockets; a self-connect there reads back
//! its own request as the answer, which no HTTP or TLS client accepts, so it does not hang and is not pooled; but
//! hyper closes the errored connection with a plain FIN, so the port is held for the request plus `TIME_WAIT` (about
//! 60 s).
//!
//! This is not the remedy for a down peer's port: a legitimate connection can still draw that port as its ephemeral
//! source port, and two writers can cross-connect. Keeping peer ports out of the ephemeral range is (#904).

use std::{fmt, io, net::SocketAddr};

/// A connected socket whose local and peer addresses are one: a dial that reached itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelfConnected(pub SocketAddr);

impl fmt::Display for SelfConnected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "self-connect: the socket at {} connected to itself (TCP simultaneous open with its own ephemeral port; \
             nothing listens there), dropped to release the port",
            self.0
        )
    }
}

impl std::error::Error for SelfConnected {}

impl From<SelfConnected> for io::Error {
    fn from(e: SelfConnected) -> Self {
        io::Error::new(io::ErrorKind::ConnectionRefused, e)
    }
}

/// `Err` when a connected socket's `local` and `peer` addresses are one — pass the socket's own `local_addr()` and
/// `peer_addr()`. The caller drops the socket and counts the refusal. An address the socket cannot report is not a
/// self-connect: the dial's own error handling owns that case.
pub fn refuse(local: io::Result<SocketAddr>, peer: io::Result<SocketAddr>) -> Result<(), SelfConnected> {
    match (local, peer) {
        (Ok(l), Ok(p)) if l == p => Err(SelfConnected(l)),
        _ => Ok(()),
    }
}

/// Pass `s`, a socket just connected, through: `Err` when it connected to itself, in which case it has been closed with
/// an abortive reset (zero linger), so the port is free **at once** — no FIN exchange with itself and no `TIME_WAIT`,
/// either of which would keep a later `bind` of the port failing, `SO_REUSEADDR` or not, while it lasts. A zero linger
/// never blocks the close. Works for any socket `socket2` can borrow: tokio's and the standard library's `TcpStream`.
pub fn check<S>(s: S) -> Result<S, SelfConnected>
where
    for<'a> socket2::SockRef<'a>: From<&'a S>,
{
    let verdict = {
        let r = socket2::SockRef::from(&s);
        let addr = |a: io::Result<socket2::SockAddr>| {
            a.and_then(|a| a.as_socket().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput)))
        };
        let verdict = refuse(addr(r.local_addr()), addr(r.peer_addr()));
        if verdict.is_err() {
            let _ = r.set_linger(Some(std::time::Duration::ZERO));
        }
        verdict
    };
    verdict.map(|()| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_at_both_ends_is_refused_and_two_are_not() {
        let a: SocketAddr = "127.0.0.1:40001".parse().unwrap();
        let b: SocketAddr = "127.0.0.1:40002".parse().unwrap();
        assert_eq!(refuse(Ok(a), Ok(a)), Err(SelfConnected(a)));
        assert_eq!(refuse(Ok(a), Ok(b)), Ok(()));
        // Same port, another address: a connection to a peer on another interface, not a self-connect.
        assert_eq!(refuse(Ok(a), Ok("127.0.0.2:40001".parse().unwrap())), Ok(()));
        assert_eq!(refuse(Err(io::ErrorKind::NotConnected.into()), Ok(a)), Ok(()));
        assert_eq!(refuse(Ok(a), Err(io::ErrorKind::NotConnected.into())), Ok(()));
        let e: io::Error = SelfConnected(a).into();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionRefused);
        assert!(e.to_string().contains("self-connect"), "{e}");
    }

    /// A real self-connected socket — Linux only: macOS refuses the connect (`EINVAL`).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_socket_connected_to_itself_is_refused() {
        let sock = tokio::net::TcpSocket::new_v4().unwrap();
        sock.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let own = sock.local_addr().unwrap();
        let s = sock.connect(own).await.expect("Linux: a socket bound to a port connects to its own address");
        assert_eq!(refuse(s.local_addr(), s.peer_addr()), Err(SelfConnected(own)));
        assert_eq!(check(s).err(), Some(SelfConnected(own)));
        // Released at once: a listener binds the port straight after, as a node's (`SO_REUSEADDR`) does.
        let l = tokio::net::TcpSocket::new_v4().unwrap();
        l.set_reuseaddr(true).unwrap();
        l.bind(own).expect("the port is free as soon as the self-connected socket is refused");
    }

    #[test]
    fn a_connection_to_a_listener_passes_through() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let c = std::net::TcpStream::connect(l.local_addr().unwrap()).unwrap();
        assert!(check(c).is_ok());
    }
}
