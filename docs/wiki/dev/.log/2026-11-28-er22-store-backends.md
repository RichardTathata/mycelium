## [2026-11-28] ingest | ER22: the object-store adapter advertises only the stores it is built with

Decision D8 of the engineering-review plan: stop advertising the HTTPS and Azure object stores rather than build them.
`mycelium-wasm-host/Cargo.toml` enables `object_store`'s `aws` and `gcp` features only, so `parse_url_opts` refuses
`az://…`, an `https://` URL on a `*.core.windows.net` host and an `https://` URL on any host it does not read as S3
(`feature for … not enabled`). A plain HTTP(S) blob server is still read by `HttpLibrarySource`, which is a different
type. Pinned by `object_store_source::tests::azure_and_plain_https_stores_are_refused_when_opened`.

Pages: `docs/operations/artifacts.md`, `docs/operations/what-is-proven.md`, `docs/operations/crown-jewel.md`,
`docs/threat-model.md`, `docs/features/artifact-library.md` (*Not built*), `docs/features/egress-allow-list.md`; the
module doc of `object_store_source.rs`, `mycelium-artifact`'s help and the crate README.
