//! **A 2.46 node and this one refuse each other, and neither keeps nor passes on anything of the other's.** Here with
//! the bytes a released 2.46.0 sends (`tests/fixtures/wire/2.46.0.txt`), at both doors; `scripts/test-wire-refusal.py`
//! runs the released binary itself beside this build, in both directions.
#![cfg(feature = "gateway")]
use crate::test_util::alloc_port;
use crate::{GossipAgent, GossipConfig, NodeId};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The bytes `name` holds in the fixture.
fn sent_by_2_46(name: &str) -> Vec<u8> {
    mycelium_core::wire_fixture::read(mycelium_core::wire_fixture::FROM_2_46, name).swap_remove(0).1
}

async fn until(within: Duration, mut f: impl FnMut() -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < deadline {
        if f() { return true; }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f()
}

async fn stats(http: u16) -> serde_json::Value {
    reqwest::get(format!("http://127.0.0.1:{http}/stats")).await.unwrap().json().await.unwrap()
}

async fn node(peers: Vec<NodeId>) -> (GossipAgent, u16) {
    let (port, http) = (alloc_port(), alloc_port());
    let mut cfg = GossipConfig::default();
    (cfg.bind_port, cfg.http_port, cfg.bootstrap_peers) = (port, Some(http), peers);
    let a = GossipAgent::new(NodeId::new("127.0.0.1", port).unwrap(), cfg);
    a.start().await.unwrap();
    (a, http)
}

/// **A 2.46 node's write and its failure-detector ping are each refused at the first byte that names their version**: the
/// connection is closed, the ping is not answered, nothing of either is in this node's store or peers, or at the peer it
/// gossips to; and each is counted at its door.
///
/// Seen failing first: the write was stored here and at the peer, and the ping's sender became a peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_2_46_nodes_frame_and_datagram_are_refused_counted_and_kept_nowhere() {
    let (a, http) = node(vec![]).await;
    let (b, _) = node(vec![a.node_id().clone()]).await;
    assert!(until(Duration::from_secs(20), || a.peers().contains(b.node_id()) && b.peers().contains(a.node_id())).await);

    let addr = a.node_id().to_socket_addr();
    let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    tcp.write_all(&sent_by_2_46("write")).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(5), tcp.read(&mut [0u8; 1])).await;
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    udp.send_to(&sent_by_2_46("ping"), addr).await.unwrap();
    let answered = tokio::time::timeout(Duration::from_secs(1), udp.recv_from(&mut [0u8; 2048])).await.is_ok();

    // A write of this node's after both: once the peer has it, anything passed on before it has had its time.
    let _ = a.kv().set("after-both", bytes::Bytes::from_static(b"v"));
    assert!(until(Duration::from_secs(20), || b.kv().get("after-both").is_some()).await);

    let old = NodeId::new("127.0.0.1", 49_884).unwrap();
    let mut kept = Vec::new();
    for (name, n) in [("this node", &a), ("its peer", &b)] {
        if n.kv().get("from-2.46").is_some() { kept.push(format!("{name}: the write")); }
        if n.peers().contains(&old) { kept.push(format!("{name}: the sender, as a peer")); }
    }
    assert_eq!(kept, Vec::<String>::new());
    assert!(!answered, "the ping was answered");
    assert!(matches!(closed, Ok(Ok(0)) | Ok(Err(_))), "the connection stayed open: {closed:?}");
    let seen = stats(http).await;
    assert_eq!(seen["wire_version_refused"], 2, "{seen}");
    assert_eq!(a.system_stats().wire_version_refused, 2);
    assert_eq!(seen["wire_version_refused_by_door"], serde_json::json!({ "frame": 1, "datagram": 1 }), "{seen}");
    a.shutdown().await;
    b.shutdown().await;
}

/// **The digest a node shows is its fixtures'**, so a change of the wire's bytes, or of what a signature on it covers, shows as
/// one: the signatures in `13.txt` are filler, so a changed signed layout moves nothing there.
#[test]
fn the_digest_is_the_pinned_bytes() {
    use sha2::Digest;
    let vectors = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sig-v3");
    let mut files: Vec<_> = std::fs::read_dir(vectors).unwrap().map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    let mut pinned = mycelium_core::wire_fixture::THIS_RELEASE.to_string();
    for file in &files {
        let file: serde_json::Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        pinned.extend(file["vectors"].as_array().unwrap().iter().map(|v| v["signed_bytes_hex"].as_str().unwrap()));
    }
    assert!(files.len() > 30, "the signing envelope's vectors: {}", files.len());
    let digest = sha2::Sha256::digest(pinned.as_bytes());
    let short: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    assert_eq!(mycelium_core::framing::WIRE_DIGEST, short, "WIRE_DIGEST in mycelium-core/src/framing.rs");
}

/// **A frame and a datagram of this version that cannot be read are dropped and counted**, and the frame's connection goes on;
/// `/stats` says which version and which bytes this build speaks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_frame_and_datagram_are_dropped_and_counted_by_door() {
    let (a, http) = node(vec![]).await;
    let addr = a.node_id().to_socket_addr();
    let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    // A variant no message has, then a write on the same connection.
    mycelium_core::framing::write_frame(&mut tcp, &[0xff; 20]).await.unwrap();
    let mut write = mycelium_core::wire_fixture::read(mycelium_core::wire_fixture::THIS_RELEASE, "frame/data-tombstone").swap_remove(0).1;
    let tombstone = 5 + 4 + 8 + 8 + 1; // the frame's header, the variant, nonce, sender and ttl
    write[tombstone] = 0;
    tcp.write_all(&write).await.unwrap();
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    udp.send_to(&[mycelium_core::swim::SWIM_DATAGRAM_VERSION, 0xff, 0xff], addr).await.unwrap();
    assert!(until(Duration::from_secs(10), || a.kv().get("cap/n/k").is_some()).await, "the connection was closed");
    let mut seen = serde_json::Value::Null;
    for _ in 0..200 {
        seen = stats(http).await;
        if seen["wire_unreadable"] == 2 { break; }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(seen["wire_unreadable_by_door"], serde_json::json!({ "frame": 1, "datagram": 1 }), "{seen}");
    assert_eq!((&seen["wire_unreadable"], &seen["wire_version_refused"]), (&2.into(), &0.into()), "{seen}");
    assert_eq!((&seen["wire_version"], &seen["wire_digest"]), (&13.into(), &mycelium_core::framing::WIRE_DIGEST.into()), "{seen}");
    a.shutdown().await;
}
