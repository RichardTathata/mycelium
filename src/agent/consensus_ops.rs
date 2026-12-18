//! Declares no items, and nothing in the crate uses it (`signal_ops.rs`, the file it once served, was never a module
//! and is removed).
//!
//! All consensus operations are exposed via [`ConsensusHandle`](super::ConsensusHandle)
//! (accessed through [`GossipAgent::consensus`](super::GossipAgent::consensus)).
