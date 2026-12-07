//! # mycelium-core — the Mycelium substrate (Layers I + II)
//!
//! This crate carries the broker-less substrate: the gossip transport, the
//! last-write-wins KV store (HLC-ordered, anti-entropy synced), and the
//! signal/boundary mesh. It has **no concept of agreement, coordination, or
//! workflow** — those (consensus, capabilities, services, gateway) live in the
//! full [`mycelium`](https://docs.rs/mycelium) crate, which depends on this one.
//!
//! The split (ROADMAP §v2.0 M1) lets bare-metal / embedded callers depend on the
//! substrate without pulling in the Layer III+ dependency tree, and draws the crate
//! boundary at the documented II↔III seam. The substrate never references a
//! higher-layer type (the inverted-dependency invariant — see `docs/philosophy.md`).

#![deny(unsafe_code)]

// The provisional OID features cannot be enabled by accident (the maintainer's decision of 2026-12-04; RELEASING.md
// § 2). Each lets a build issue and read certificates under a documentation-PEN placeholder OID (`tls::CONSENT_GRADE_OID`,
// `tls::CA_GENERATION_OID`) that is permanent once a certificate carries it. This is a library, so a downstream crate
// could turn either feature on; it must also build with `--cfg mycelium_unstable_provisional_oids` (in RUSTFLAGS and
// RUSTDOCFLAGS), which nothing else reads. `scripts/check-provisional-oid-cfg.sh` shows both sides in CI.
#[cfg(all(feature = "provisional-consent-grade", not(mycelium_unstable_provisional_oids)))]
compile_error!(
    "mycelium-core's feature `provisional-consent-grade` needs `--cfg mycelium_unstable_provisional_oids` \
     (RUSTFLAGS and RUSTDOCFLAGS): it issues and reads consent certificates under a provisional placeholder OID \
     (tls::CONSENT_GRADE_OID) that no shipped build may carry — test builds only"
);
#[cfg(all(feature = "provisional-ca-generation", not(mycelium_unstable_provisional_oids)))]
compile_error!(
    "mycelium-core's feature `provisional-ca-generation` needs `--cfg mycelium_unstable_provisional_oids` \
     (RUSTFLAGS and RUSTDOCFLAGS): it mints and reads CA roots under a provisional placeholder OID \
     (tls::CA_GENERATION_OID) that no shipped build may carry — test builds only"
);

pub mod codec;
pub mod config;
pub mod serde_fixint;
pub mod connection;
pub mod context;
pub mod control_lane;
pub mod error;
pub mod framing;
pub mod hlc;
/// The replay seams (item 6 PR 3) — production's route to the deterministic kernel.
pub mod sim_seam;
pub mod rule;
pub mod decision;
pub mod kv_handle;
pub mod kv_persist;
pub mod locality;
pub mod log_cursor;
pub mod mesh_handle;
pub mod bounds;
pub mod erasure;
pub mod node_id;
pub mod ops;
pub mod persistence;
pub mod rate;
pub mod receipt;
pub mod outbound;
pub mod removal;
pub mod schema_handle;
pub mod seen;
pub mod self_connect;
pub mod signal;
pub mod stall;
pub mod store;
pub mod stream;
pub mod swim;
pub mod swim_membership;
pub mod tls;
/// A developer's software consent key (identity-and-lifecycle I7, P7): generated, kept private and used to sign.
#[cfg(feature = "tls")]
pub mod consent_key;
pub mod writer;
/// Ed25519 golden vectors (`tests/fixtures/ed25519/vectors.json`): the ed25519-dalek 2 → 3 upgrade changed no byte.
#[cfg(all(test, feature = "tls"))]
mod ed25519_golden_tests;

// Root-level re-exports of the substrate's primary types, so `crate::NodeId`,
// `crate::GossipConfig`, `crate::CoreCtx`, … resolve both inside this crate and
// (via `mycelium`'s re-exports) unchanged in the full crate.
pub use config::GossipConfig;
pub use context::{CoreCtx, ReplyInterceptor};
pub use framing::MAX_FRAME_BYTES;
pub use kv_handle::{KvHandle, LogEntry};
pub use mesh_handle::MeshHandle;
pub use node_id::NodeId;
pub use schema_handle::{SchemaError, SchemaHandle, SchemaPublishResult};
pub use store::{QuorumObserver, QuorumTrackerList};
