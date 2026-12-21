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
    use mycelium::{CapFilter, KvHandle};
    use mycelium_wasm_host::{ArtifactKind, InstallableCatalog, InstallableEntry, PublisherBindings};

    /// The line a hand-wired installer installs for `filter`, from the gossiped catalogue in `kv`: of the lines of
    /// `kind` — the kind this installer's host runs, which `resolve_bound` leaves to the caller — the cheapest one
    /// whose provenance verifies under `trusted` and that is loadable under `reviewers`
    /// (`InstallableCatalog::resolve_bound`, which checks before it chooses). `None` until such a line has gossiped
    /// in — a cheaper unsigned line any member gossiped, or a cheaper trusted line of another kind, is never the one
    /// returned, so neither can hold the install off.
    ///
    /// SR5: the installer accepts each key in `trusted` for the one capability it asks for — `filter`'s `ns/name`, its
    /// promise about its own install — so each is bound to that name ([`PublisherBindings`]); an unbound trusted key is
    /// refused from the release after 2.44.0 (#1060).
    pub fn trusted_line(
        kv: &KvHandle, filter: &CapFilter, kind: ArtifactKind, trusted: &[[u8; 32]], reviewers: &[[u8; 32]],
    ) -> Option<InstallableEntry> {
        let mut of_kind = InstallableCatalog::new();
        for line in InstallableCatalog::from_kv(kv).entries().iter().filter(|e| e.kind == kind) {
            of_kind.add(line.clone());
        }
        of_kind.resolve_bound(filter, trusted, &bound_to(filter, trusted), reviewers).cloned()
    }

    /// Each of `trusted` bound to `filter`'s `ns/name`: what a hand-wired installer of that one capability accepts.
    fn bound_to(filter: &CapFilter, trusted: &[[u8; 32]]) -> PublisherBindings {
        let mut bindings = PublisherBindings::new();
        if let Ok(name) = NamespacePattern::parse(&format!("{}/{}", filter.namespace, filter.name)) {
            for key in trusted {
                // A key listed twice is bound once; `bind` refuses the second.
                let _ = bindings.bind(*key, vec![name.clone()]);
            }
        }
        bindings
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use ed25519_dalek::SigningKey;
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
            let publisher = SigningKey::from_bytes(&[0x51; 32]);
            let trusted = [publisher.verifying_key().to_bytes()];
            let filter = CapFilter::new("route", "optimize");
            let line = |seed: &[u8], size: u64| {
                InstallableEntry::new(Capability::new("route", "optimize"), ArtifactId::of(seed)).with_cost(size, 1)
            };
            let wasm = ArtifactKind::WasmComponent;
            let signed = line(b"the publisher's optimizer", 52_266).signed_by(&publisher);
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
            let blob = line(b"the publisher's weights", 2).with_kind(ArtifactKind::Blob).signed_by(&publisher);
            assert!(publish_installable(&kv, &blob));
            assert_eq!(InstallableCatalog::from_kv(&kv).resolve_bound(&filter, &trusted, &bound_to(&filter, &trusted), &[]), Some(&blob),
                "the blob line is trusted and cheaper");
            assert_eq!(trusted_line(&kv, &filter, wasm, &trusted, &[]).as_ref(), Some(&signed),
                "a trusted line of another kind does not stall the install either");
            assert_eq!(trusted_line(&kv, &filter, ArtifactKind::Blob, &trusted, &[]).as_ref(), Some(&blob));
        }
    }
}
