//! The item ledger — **what a companion's store knows of its items, and how two stores become one**.
//!
//! **For `mycelium-tuple-space` and `mycelium-blackboard`, which stand on it.** Its types are public so that those crates can use them, and may change with
//! them in any release.
//!
//! `mycelium-tuple-space` and `mycelium-blackboard` each hold items on one primary and its mirrors. This module is the
//! part they will share: the name of an item ([`ItemId`], [`ItemRef`]), what a store knows of it ([`Ledger`]), the pages by
//! which two stores compare ([`Pass`]), the order of a lane ([`Lane`]), the log ([`Log`]) and the two of them changed
//! together ([`Store`]). [`role`] decides which node of a namespace serves, and [`driver`] runs that on a live node.
//!
//! # One value for each item
//!
//! An item keeps one id for its whole life. Its **hop** starts at 0 and goes up by one each time the item advances to a
//! next stage. For each id a store holds one [`Value`], and values have one order, the same at every node:
//!
//! ```text
//! unknown < live at hop 0 < done at hop 0 < live at hop 1 < done at hop 1 < …
//! ```
//!
//! Two contents at one hop are ordered by their [`Fingerprint`]. **There is one operation, [`Ledger::apply`]: hold this
//! value if it is larger.** A put, an advance, a completion, a replicated change, a page from another store and a record
//! read back from a log are all that operation, so each may come late, twice or in any order, and the result is the same.
//! **That holds for values that are not refused.** Whether a completion is refused ([`Ledger::admit`]) can depend on what the
//! store holds when it comes: a refused completion ends the item if it is live here, and is not remembered if it is not, so an
//! item that comes after its refused completion is live.
//!
//! What follows from the order:
//!
//! - **Absence says nothing.** Only a completion, held as a [`Run`], says that an item is done.
//! - **An advance is not lost to a completion of the hop before it.** Where one side of a split finished an item and the
//!   other advanced it, the item goes on.
//! - **Of two contents at one hop, one stands and the other is dropped.** It is reported as a [`Conflict`]: a result that
//!   a caller was told is accepted is lost there. The same happens to a put when a copied virtual machine issues an id
//!   its original also issued.
//!
//! # What it costs
//!
//! Completions of neighbouring ids at one hop are one run, however many. Where items finish at different hops the runs
//! grow with the number completed: [`Ledger::done_runs`] is the gauge, and a warning is logged each time it doubles past
//! [`DONE_RUNS_WARN`]. Runs are never joined across hops and new work is never refused for them. A term with
//! completions is not forgotten either ([`Ledger::terms_known`]); past [`TERMS_KNOWN`] another store's completions of a
//! term that is new here are refused, but for items held here.
//!
//! # What it does not protect against
//!
//! A completion is believed. A member that can send one can end any item; who may send is the companion's business. A
//! completion is refused only where it cannot be true or would be remembered for nothing ([`Judge`]). [`Ledger::digest`]
//! tells two honest stores apart and is not a commitment.

pub mod caller;
mod crc;
mod disk;
pub mod driver;
mod id;
mod lane;
mod lease;
mod ledger;
mod log;
mod page;
pub mod role;
mod store;
mod wire;

#[cfg(test)]
mod driver_tests;
#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod wire_tests;

pub use id::{FAR_AHEAD_MS, IdParseError, IdSource, ItemId, ItemRef, LAST_COUNTER, Term};
pub use lane::{Lane, Offer, Ticket};
pub use ledger::{Admitted, Applied, Body, Change, Conflict, DONE_RUNS_WARN, Fingerprint, Judge, Ledger, Run, Standing, TERMS_KNOWN, Value};
pub use log::{Cut, History, Log, LogConfig, LogError, Opened, Refused, Rewritten, Stored, TooLong, put_part, take_part};
pub use page::{Ack, Answer, Ask, ENTRY_BYTES, LARGEST_BODY, Limits, PAGE_ENTRIES, PageError, Pass, Received, Step, Unconfirmed};
pub use store::{Maintained, Opening, Placed, Store, StoreError, Taken};
