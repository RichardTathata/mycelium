# Library, not platform — the binding deployment framing

↑ [strategy](strategy.md) · user-confirmed; binding on all docs and explanations

Mycelium is an embedded Rust library: **no daemon, no control plane, no broker**. A cluster
is *emergent from network reachability*. Deployment is whatever the devops team already
uses (K8s, cloud, Puppet…). Each cluster is standalone and isolated by construction; the
mgmt view sees only its own mesh. Fleet/datacenter observability belongs to the operator's
stack (Prometheus/Grafana, Datadog) aggregating each cluster's `/metrics` — never a
Mycelium cross-cluster feature (the `cluster_name` label exists precisely to support the
operator's aggregation). The correct analogy: Hazelcast-embedded / etcd-embedded. Never
write "platform" or "runtime cluster".

**A platform around the library, sketched (2026-12-09).** At the maintainer's request a hypothetical platform
distribution was sketched — [`docs/design/platform-sketch.md`](../../../design/platform-sketch.md), **not a plan, no
rows, no commitment**. It keeps this framing: such a platform would be a *separately named distribution around* the
library, every service in it a participant that promises to the fleet and never a dependency of the fleet's execution
(if it goes away the fleet keeps gossiping, deciding, healing and enforcing; management, visibility and new
provisioning stop). The cross-node aggregation this page assigns to the operator's stack is what such a distribution would
hold — as an operator's stack around the library, never as a feature of the library. The library's own wording rule
above — never call *the library* a platform — is unchanged.
