//! `mycelium-wasm-host` — the WASM Component host for Mycelium (v2.0 **WS-E M12**).
//!
//! This is the *install mechanism* of the autonomic-provisioning chain
//! (M12 → M15 → M14; see `docs/plans/v2.0.md` §WS-E). A capability can be shipped as a
//! sandboxed **WASM component**, pulled by content address, instantiated here, and made to
//! provide a capability on the local node — the OSGi-bundle analogue Rust natively lacks.
//!
//! ## The host ⇄ component boundary (the load-bearing artifact)
//!
//! A component runs **sandboxed, in-process** (wasmtime). It touches the node **only** through a
//! **WIT world** — the typed host/guest contract in the crate's `wit/host.wit`. This is in-process FFI over
//! the Component-Model canonical ABI, **not** a socket:
//!
//! - The host's **imports** (what a component may call) are a *capability-scoped projection* of
//!   Mycelium's public handles — confined KV, confined signal emit, log. This is the one place the
//!   substrate's detection-not-prevention posture flips to genuine **prevention**: the guest is
//!   untrusted foreign code in the node's own process, so the host mediating every import is
//!   legitimate. What is confined, exactly: **`kv`** reads and writes land under
//!   `comp/{node}/{namespace}/…` and nowhere else (`confine_key`); **`mesh.emit`** sends only a
//!   kind under `comp/{namespace}/…` or one the host listed for the component, and never a
//!   protected RPC kind — `mcp.invoke`, `skill.invoke`, `llm.invoke`, the node's
//!   `protected_rpc_kinds` — whose doors check authority, nor one of the substrate's own kinds
//!   (`consensus.*`, `sys.*`, `invoke.bulk`) or an RPC reply kind (`rpc.result`, `bulk.result`),
//!   listed or not (`confine_kind`); a refused emit is
//!   dropped, logged and counted (`mycelium_wasm_host_emits_refused_total`). Not confined: `log`,
//!   and the *payload* of an admitted emit. Bounded beside them: an instance's **linear memory**
//!   (`DEFAULT_MEMORY_LIMIT_BYTES`, 256 MiB, per instance via `HostState::with_memory_limit`) and,
//!   on a metered host, its **fuel** per call.
//! - The component's **export** `handle(request) -> response` is the capability entry point the
//!   host calls on an inbound invocation.
//!
//! WIT imports = the component's *requires*; WIT exports = its *provides* (M15's one-hop contract).
//!
//! ## Companion-crate contract
//!
//! Built **entirely on Mycelium's public API**; `wasmtime` is confined to this crate and never
//! leaks into `mycelium` / `mycelium-core` (WS-A dep-tree invariant). Same posture as
//! `mycelium-tuple-space`.

#![deny(unsafe_code)]

mod artifact;
mod catalog;
mod confine;
mod host;
mod http_source;
mod librarian;
mod mesh_source;
mod provisioner;
mod resources;
mod runtime;
mod stem;
// SR3's profile revision at the stem's start path, on a node providing every other requirement.
#[cfg(test)]
mod secure_profile_tests;
mod task;
mod tools;
#[cfg(feature = "object_store")]
mod object_store_source;

pub use artifact::{
    verify_artifact, ArtifactId, ArtifactIdError, ArtifactKind, ArtifactSource, FsLibrarySource,
    InMemorySource, RangedArtifactSource, VerifyError,
};
pub use catalog::{
    Acceptance, ENTRY_FORMAT_VERSION_V2, PublisherBindings, PublisherStanding,
    publish_installable, InstallableCatalog, InstallableEntry, Manifest, ManifestError,
    ResourceRequirements, ENTRY_FORMAT_VERSION, INSTALLABLE_PREFIX, MANIFEST_FILE,
};
pub use confine::{confine_key, confine_kind, ConfinementError, COMPONENT_KV_PREFIX, COMPONENT_SIGNAL_PREFIX};
pub use host::{HostState, Instance, Request, Response, WasmHost, WasmHostError, DEFAULT_MEMORY_LIMIT_BYTES};
pub use http_source::{
    BlobFetcher, DiskStagedSource, HttpLibrarySource, PrefetchingSource, RangedBlobFetcher,
    StageOutcome, DEFAULT_HTTP_CONNECT_TIMEOUT, DEFAULT_HTTP_READ_TIMEOUT, DEFAULT_MAX_IN_MEMORY_BYTES, DEFAULT_MAX_STAGE_BYTES,
    DEFAULT_RANGE_CHUNK_BYTES,
};
pub use librarian::{
    librarian_filter, spawn_librarian, LibrarianConfig, LibrarianHandle, ManifestSource, LIBRARIAN_NAME,
    LIBRARIAN_NS,
};
pub use mesh_source::{pull_artifact, serve_artifacts, MeshArtifactSource, ARTIFACT_FETCH_KIND, MeshRangedFetcher, ARTIFACT_SIZE_KIND, ARTIFACT_RANGE_KIND, MESH_RANGE_CHUNK_BYTES};
pub use provisioner::{shadow_name, shadow_namespace, verify_published_head, BindingCounts, InstallRights, Provisioner, SupervisionPolicy, TrustListError, DEFAULT_INSTALL_DEADLINE};
pub use stem::{attach_before_start, resolve_serve_key, start_egress_proxies, start_egress_proxies_on, stem_doctor, Stem, StemError, StemOptions, StemSource};
pub mod activation;
// Confined activations (post-360 row M): an `[[activation]]` run under its `[activation.confine]` profile.
pub mod activation_sandbox;
pub use activation_sandbox::{confinement_assessment, Confinement};
// The egress proxy a confined activation reaches the network through (post-360 rows L and M).
pub mod activation_egress;
// The user owning a loopback connection's client socket, from the kernel (#644's round-3 review).
pub mod peer_uid;
pub use activation_egress::{egress_assessment, EgressCounts, EgressProxy};
/// The provisioning rules, described — the catalogue entries the stem pilot instruments (plan I1).
pub mod rules;
#[cfg(feature = "llm")]
pub mod serve;
#[cfg(feature = "gateway")]
pub mod gateway;
#[cfg(feature = "gateway")]
#[allow(deprecated)] // `artifact_router` (#1060, `deprecations.md` §243): kept on the 2.x line, re-exported as before
pub use gateway::artifact_router;
#[cfg(feature = "gateway")]
pub use gateway::{artifact_router_with_bindings, ArtifactGateway};
pub use tools::{
    accept as accept_entry, acceptance_problem, build_entry, kind_from_name, kind_name, list as list_manifest,
    publish as publish_artifact, publisher_from_str, read_description_and_bytes, render_entry, select_entry,
    signing_key_from_hex, verify as verify_library, verify_against_unit as verify_library_against_unit, AcceptOutcome,
    PublishOutcome, UnitTrust, VerifyReport,
};
#[cfg(feature = "object_store")]
pub use object_store_source::{
    accept_in_store, dial_hosts, list_store, publish_to_store, verify_store, verify_store_against_unit, ObjectStoreFetcher,
};
pub use resources::{ResourceProbe, SystemResourceProbe};
pub use runtime::{
    cap_invoke_kind, ArtifactRuntime, BlobRuntime, EntryActivateFn, FuelPolicy, InstallError, Installed, InvocationLog,
    InvocationOutcome, InvocationRecord, ProgressFn, RuntimeCtx, WasmComponentRuntime, INVOCATION_LOG_CAP,
};
