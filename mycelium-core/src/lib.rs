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
// § 2). Until the registered IANA PEN 67762 each let a build issue and read certificates under a documentation-PEN
// placeholder OID; since it, both OIDs (`tls::CONSENT_GRADE_OID`, `tls::CA_GENERATION_OID`) are open to every build
// and each feature is a test build's switch only — it exposes the thread-local switch that closes an OID's gate and,
// for the consent grade, a signer that signs a consent decision with no person at a device. Neither belongs in a
// shipped build. This is a library, so a downstream crate could turn either feature on; it must also build with
// `--cfg mycelium_unstable_provisional_oids` (in RUSTFLAGS and RUSTDOCFLAGS), which nothing else reads. Kept after the
// registration as the conservative choice, pending the maintainer's decision whether to retire it (deprecations.md
// §196). `scripts/check-provisional-oid-cfg.sh` shows both sides in CI.
#[cfg(all(feature = "provisional-consent-grade", not(mycelium_unstable_provisional_oids)))]
compile_error!(
    "mycelium-core's feature `provisional-consent-grade` needs `--cfg mycelium_unstable_provisional_oids` \
     (RUSTFLAGS and RUSTDOCFLAGS): it exposes the consent grade's test switches (a gate closed on one thread, a \
     signer with no person at a device) that no shipped build may carry — test builds only"
);
#[cfg(all(feature = "provisional-ca-generation", not(mycelium_unstable_provisional_oids)))]
compile_error!(
    "mycelium-core's feature `provisional-ca-generation` needs `--cfg mycelium_unstable_provisional_oids` \
     (RUSTFLAGS and RUSTDOCFLAGS): it exposes the caGeneration gate's test switch (closed on one thread) that no \
     shipped build may carry — test builds only"
);

/// The values that reach the store at the keys somebody observes.
pub mod arrivals;
pub mod codec;
pub mod config;
pub mod serde_fixint;
pub mod connection;
pub mod context;
pub mod control_lane;
pub mod error;
pub mod frames;
pub mod framing;
pub mod decision_clock;
pub mod hlc;
// The replay seams (item 6 PR 3) — production's route to the deterministic kernel. (A plain comment: see `consent_key`.)
pub mod sim_seam;
pub mod rule;
pub mod decision;
pub mod kv_handle;
pub mod kv_persist;
pub mod local_wait;
pub mod locality;
pub mod log_cursor;
pub mod mesh_handle;
pub mod bounds;
pub mod erasure;
pub mod node_id;
pub mod ops;
pub mod persistence;
pub mod process;
pub mod busy;
pub mod rate;
pub mod receipt;
pub mod outbound;
pub mod owner_only;
pub mod removal;
pub mod route_ask;
pub mod schema_handle;
pub mod seen;
pub mod self_connect;
pub mod signal;
pub mod stall;
pub mod store;
pub mod stream;
pub mod swim;
pub mod swim_health;
pub mod swim_membership;
pub mod tls;
// A developer's software consent key (identity-and-lifecycle I7, P7): generated, kept private and used to sign.
// A plain comment, not `///`: an outer doc beside the module's `//!` docs makes rustdoc resolve their links here.
#[cfg(feature = "tls")]
pub mod consent_key;
// The signing envelope: the one place that builds, signs and verifies `mycelium/sig/v3` bytes, and the registry of domains.
#[cfg(feature = "tls")]
pub mod sig;
// The signatures that are not in the signing envelope, one function for each kind.
#[cfg(feature = "tls")]
#[doc(hidden)]
pub mod unenveloped;
pub mod writer;
#[cfg(any(test, feature = "test-support"))]
pub mod wire_fixture;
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
