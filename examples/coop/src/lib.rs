//! Food-Rescue Co-op example suite — shared harness (`common`).
//!
//! A network of **depot** nodes rescues surplus food and routes it to community kitchens with
//! **no central dispatcher**. Each example binary is a facet of this one world; this library is
//! the shared harness they all build on. See `docs/plans/example-suite.md` for the full plan.
//!
//! - [`common::domain`] — the constructive domain vocabulary (`Donation`, zones).
//! - [`common::facts_lens`] — mounts the WS-F AgentFacts edge endpoint on every depot, so any
//!   running example can be inspected live at `/.well-known/agent-facts.json`.
//! - [`common::bootstrap`] — spins up depot agents with consistent config (gateway + tls identity).

#![deny(unsafe_code)]

pub mod card_feed;
pub mod common;

/// The hand-wired install's one choice of catalogue line, shared by the `catalog`, `catalog_viz` and `mcp_toolgrowth`
/// demos (SR8, `docs/plans/external-security-review-2026-12-17.md`).
#[cfg(feature = "wasm")]
pub mod install {
    use mycelium::capability::NamespacePattern;
    use mycelium::sig::KeyId;
    use mycelium::{CapFilter, KvHandle};
    use mycelium_wasm_host::{ArtifactKind, InstallableCatalog, InstallableEntry, PublisherBindings};

    /// The line a hand-wired installer installs for `filter`, from the gossiped catalogue in `kv`: of the lines of
    /// `kind` — the kind this installer's host runs, which `resolve_bound` leaves to the caller — the cheapest one
    /// whose provenance verifies under `trusted` and that is loadable under `reviewers`
    /// (`InstallableCatalog::resolve_bound`, which checks before it chooses). `None` until such a line has gossiped
    /// in — a cheaper unsigned line any member gossiped, or a cheaper trusted line of another kind, is never the one
    /// returned, so neither can hold the install off.
    ///
    /// SR5: each key in `trusted` is bound to [`EXAMPLE_BINDING`], the namespaces this example's operator declares the
    /// demo publisher may provide ([`example_bindings`]). The binding is the operator's standing promise. It is never
    /// derived from `filter`: a binding made from the request would accept a trusted key for whatever is asked, which is
    /// the pre-#1060 reading. A trusted key no binding names is refused from the release after 2.44.0 (#1060).
    ///
    /// The demos that use it install no proposal, so it names no fleet: an acceptance for one fleet is not read as one here.
    pub fn trusted_line(
        kv: &KvHandle, filter: &CapFilter, kind: ArtifactKind, trusted: &[KeyId], reviewers: &[KeyId],
    ) -> Option<InstallableEntry> {
        let mut of_kind = InstallableCatalog::new();
        for line in InstallableCatalog::from_kv(kv).entries().iter().filter(|e| e.kind == kind) {
            of_kind.add(line.clone());
        }
        of_kind.resolve_bound(filter, trusted, &example_bindings(trusted), reviewers, None).cloned()
    }

    /// The `ns/name`s this example's operator binds the demo publisher to: the capabilities the `catalog`,
    /// `catalog_viz` and `mcp_toolgrowth` demos install. It is fixed configuration, like a stem's
    /// `[hosts].publisher_namespaces`, and is not read from a request.
    pub const EXAMPLE_BINDING: &[&str] = &["route/optimize", "tool/unit-convert"];

    /// Each of `trusted` bound to [`EXAMPLE_BINDING`].
    pub fn example_bindings(trusted: &[KeyId]) -> PublisherBindings {
        let patterns: Vec<NamespacePattern> =
            EXAMPLE_BINDING.iter().map(|p| NamespacePattern::parse(p).expect("the example's binding parses")).collect();
        let mut bindings = PublisherBindings::new();
        for key in trusted {
            // A key listed twice is bound once; `bind` refuses the second.
            let _ = bindings.bind(*key, patterns.clone());
        }
        bindings
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use mycelium::PairKey;
        use mycelium::{Capability, GossipAgent, GossipConfig, NodeId};
        use mycelium_wasm_host::{publish_installable, ArtifactId};

        /// SR8, at the demos' level: the trusted publisher's line is gossiped, then any member gossips a smaller
        /// unsigned line for the same capability. The demos chose with `resolve_best` and then checked that one line,
        /// so the decoy was chosen every time, `catalog`'s `assert!` panicked and `mcp_toolgrowth`'s loop retried the
        /// same refused choice for ever. The shared helper returns the trusted line at once.
        #[tokio::test]
        async fn a_gossiped_smaller_unsigned_line_does_not_stall_the_install() {
            let agent = GossipAgent::new(NodeId::new("127.0.0.1", 1).unwrap(), GossipConfig::default());
            let kv = agent.kv();
            let publisher = PairKey::for_demo(0x51);
            let trusted = [publisher.id()];
            let filter = CapFilter::new("route", "optimize");
            let line = |seed: &[u8], size: u64| {
                InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(seed)).with_cost(size, 1)
            };
            let wasm = ArtifactKind::WasmComponent;
            let signed = line(b"the publisher's optimizer", 52_266).valid_for_days(365).signed_by(&publisher).unwrap();
            assert!(publish_installable(&kv, &signed));
            assert_eq!(trusted_line(&kv, &filter, wasm, &trusted, &[]).as_ref(), Some(&signed), "alone, the signed line is chosen");

            assert!(publish_installable(&kv, &line(b"a decoy", 1)));
            assert_eq!(InstallableCatalog::from_kv(&kv).resolve_best(&filter).map(|e| e.size_bytes), Some(1),
                "the decoy is what `resolve_best` would choose");
            assert_eq!(trusted_line(&kv, &filter, wasm, &trusted, &[]).as_ref(), Some(&signed),
                "the decoy does not stall the install: the trusted line is still the one chosen");

            // SR8 review round 1, L4: a cheaper line the *trusted* publisher signed, of a kind this host does not run (a
            // blob), passes `resolve_bound` — kind is the caller's check — and would be chosen every time and fail to
            // instantiate every time. The helper chooses among the lines of the kind asked for.
            let blob = line(b"the publisher's weights", 2).with_kind(ArtifactKind::Blob).valid_for_days(365).signed_by(&publisher).unwrap();
            assert!(publish_installable(&kv, &blob));
            assert_eq!(InstallableCatalog::from_kv(&kv).resolve_bound(&filter, &trusted, &example_bindings(&trusted), &[], None), Some(&blob),
                "the blob line is trusted and cheaper");
            assert_eq!(trusted_line(&kv, &filter, wasm, &trusted, &[]).as_ref(), Some(&signed),
                "a trusted line of another kind does not stall the install either");
            assert_eq!(trusted_line(&kv, &filter, ArtifactKind::Blob, &trusted, &[]).as_ref(), Some(&blob));

            // #1060 review round 1, L1: the binding is the operator's, not the request's. A trusted line for a name
            // outside `EXAMPLE_BINDING` is never chosen, however it is asked for. (Seen failing first with the helper
            // deriving its binding from `filter`: the line was chosen.)
            let other = InstallableEntry::new(Capability::new("text", "echo"), ArtifactId::of(b"outside the binding"))
                .with_cost(1, 1)
                .valid_for_days(365).signed_by(&publisher).unwrap();
            assert!(publish_installable(&kv, &other));
            assert_eq!(trusted_line(&kv, &CapFilter::new("text", "echo"), wasm, &trusted, &[]), None,
                "a request does not widen the operator's binding");
        }
    }
}
