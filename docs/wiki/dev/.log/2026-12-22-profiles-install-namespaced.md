## [2026-12-22] ingest | both production profiles require `host.install_namespaced`

**What (#1076, follow-up to #1060 / #1075):** `secure-single-domain` moves to rev 8 (27 ids) and `secure-multi-domain`
to rev 4 (34), each adding `host.install_namespaced` after `host.install_signed` (`src/agent/guarantee.rs`;
`deprecations.md` §246). Pages touched: `operations.md` (the profiles' line).

**Durable knowledge:**
- **A profile may add a guarantee that resolves on what a required one already reads, and refuse no node.** That is
  the pattern of rev 5 (`mesh.signed_writes` on `mesh.tls`), rev 6 (`gw.extra_routes_auth` on `gw.not_open`'s model)
  and now rev 8: `host_policy::install_namespaced` branches exactly as `install_signed` does (`accept_unsigned`, an
  empty `trusted_publishers`, else enforced), since #1060 made an unbound key provide nothing.
- **The claim is pinned, not assumed.** `the_production_profiles_require_install_namespaced_and_refuse_no_node_rev7_admitted`
  compares each profile's `host.*` set with the same set less the new id over a matrix of host postures. With
  `install_namespaced` planted back to rev 1's reading (not configured while a key is unbound) it failed, and so did
  the wasm host's fuel-stem control; a later revision of the guarantee that reads more must move the profiles in the open.
- **The pilot-kit doctor fixtures are hand-maintained**: their profile line and the ids the profile requires are kept
  current by hand (`scripts/check-pilot-kit.py` does not compare them to the code), so a profile revision edits all four.
