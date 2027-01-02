//! One node that serves a tuple space and a blackboard through its HTTP gateway: what the Python and TypeScript clients' live suites run
//! against (`mycelium-py/tests/live/test_companions.py`, `mycelium-ts/tests/live/companions.test.ts`).
//!
//! ```text
//! cargo run --example companions_node --features gateway -- 9331 9332
//! ```
//!
//! With `--features gateway,compliance` the node has an identity too, and one record in its audit trail.
//!
//! The arguments are the gossip port and the gateway's. Both namespaces are `live`, in memory, and both are on loopback without a token.

use mycelium::{GossipAgent, GossipConfig, NodeId};
use mycelium_blackboard::{Blackboard, BoardConfig, BoardRole};
use mycelium_tuple_space::{TupleConfig, TupleRole, TupleSpace};
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ports: Vec<u16> = std::env::args().skip(1).map(|a| a.parse()).collect::<Result<_, _>>()?;
    let [gossip, gateway] = ports[..] else { return Err("usage: companions_node GOSSIP_PORT GATEWAY_PORT".into()) };
    let mut config = GossipConfig::default();
    config.bind_address = "127.0.0.1".into();
    config.bind_port = gossip;
    config.http_port = Some(gateway);
    #[cfg(feature = "compliance")]
    let certs = {
        let dir = std::env::temp_dir().join(format!("companions-node-{gossip}-{}", std::process::id()));
        let mut tls = mycelium::TlsConfig::default();
        tls.auto_cert_dir = dir.clone();
        config.tls = Some(tls);
        dir
    };
    let agent = Arc::new(GossipAgent::new(NodeId::new("127.0.0.1", gossip)?, config));

    let mut tuples = TupleConfig::default();
    tuples.namespace = "live".into();
    tuples.role = TupleRole::Primary;
    let tuples = TupleSpace::new(Arc::clone(&agent), tuples).await?;
    let mut board = BoardConfig::default();
    board.namespace = "live".into();
    board.role = BoardRole::Primary;
    let board = Blackboard::new(Arc::clone(&agent), board).await?;

    // the routes before the start: a running gateway takes no more
    agent.with_http_routes(Arc::clone(&tuples).http_router().merge(Arc::clone(&board).http_router()));
    let shutdown = mycelium::shutdown::ShutdownSignal::install()?;
    agent.start().await?;
    #[cfg(feature = "compliance")]
    agent.audit(mycelium::AuditAction::Admin, "node:companions", "live", mycelium::AuditOutcome::Success, None)?;
    println!("tuple space and blackboard `live` at http://127.0.0.1:{gateway}");
    shutdown.wait().await?;
    tuples.shutdown().await;
    board.shutdown().await;
    agent.shutdown().await;
    #[cfg(feature = "compliance")]
    std::fs::remove_dir_all(certs)?;
    Ok(())
}
