## [2026-12-21] ingest | SR5's refusal half: a trusted publisher key no binding names is refused (#1060)

- **The invariant:** a trusted key is trusted only for the namespaces its operator bound it to. A key bound nowhere
  appears in no promise the operator made about a namespace, so the node accepts its lines nowhere. It is refused with
  the existing `namespace_not_bound` (no new code), through one predicate, `PublisherStanding::refuses` (`NotBound` or
  `Unbound`; `catalog.rs`), which every door reads: the demand and presence passes (`Provisioner::refused_by_standing`),
  staging (`refused_by_binding`), the publish route (`gw_publish`, 403) and `resolve_bound`.
- **Precedence:** a line in a substrate namespace, or one naming a plumbing mark, is left to `prov.eligible`'s
  `reserved_namespace`, the refusal no binding could lift. Because of this, SR9's trace name is unchanged now that the
  key is refused too.
- **The counter kept its meaning by changing what it counts:** `mycelium_artifact_publisher_unbound_total{at}` counts
  refusals (`demand` · `presence` · `publish`), a subset of `_namespace_not_bound_total`. `BindingCounts::unbound_installs`
  is retired at 0 beside the new `unbound_refused`.
- **The guarantee follows the refusal:** `host.install_namespaced` rev 2 resolves exactly as `host.install_signed` does.
  A profile can therefore require it without refusing a node it admits. That profile revision is not built here.
- **The no-binding APIs are deprecated, not left silently empty:** `resolve_trusted` and `artifact_router` would choose
  nothing or refuse everything, so `#[deprecated]` tells their callers.
- Pages: [security](../security.md) (SR5's paragraph); `docs/guide/deprecations.md` §243 and §240's pointer; the
  signed-catalogue, hosted-components and stem feature pages; `docs/operations/artifacts.md`, `metrics.md`;
  `docs/reference/unit-file.md`; the security-review plan's SR5 row.
