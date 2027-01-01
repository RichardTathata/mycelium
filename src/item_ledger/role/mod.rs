//! The roles of a companion's stores: one serves, the others mirror it, and two that serve become one.
//!
//! [`Machine`] has the rules. It is a pure function: a driver gives it what happened and does what it says.

pub mod advert;
mod claim;
mod copy;
mod list;
mod machine;
mod peers;
mod sight;
mod status;
#[cfg(test)]
mod tests;

pub use claim::{Act, Claim, Knows, LEASE_BYTES, Lease, Refusal, Reply, Request, Stand, choose, stands_before};
pub use copy::LONGEST_WAIT_MS;
pub use list::LIST_IDS;
pub use machine::*;
pub use sight::{Advert, LAPSE_LOOKS, Sight, view_counts_ms};
pub use status::{Behind, Counters, Status, Warning};
