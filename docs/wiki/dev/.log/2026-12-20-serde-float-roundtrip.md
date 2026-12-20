## [2026-12-20] ingest | Shipped builds parse JSON floats exactly (serde_json `float_roundtrip`)

- **The defect (pre-existing since identity-and-lifecycle I3):** serde_json's `float_roundtrip` was on only in test
  builds — the dev-dependency `jsonschema` enables it and Cargo unifies a dev-dependency's features into the test
  build. A release build read some 17-significant-digit decimals one ulp low: `95728.27934372761` as
  `0x40f75f04783120e6`, where `str::parse`, Python and ECMAScript read `…e7`. The I3 arguments digest is taken over
  the parsed value, so an SDK's RFC 8785 digest over such a float was not reproduced at the gateway (a possession /
  bound-arguments mismatch), and `dev`'s `PromptRecord::find`, which re-parses stored arguments, could refuse
  `arguments_unverified`.
- **The lesson (a bug family):** a dependency feature a dev-dependency also enables is invisible to every test; only
  the normal graph (`cargo tree -e normal,features`) shows what ships. A unit test pin
  (`serde_json_parses_floats_to_the_nearest_double`) guards only beside the script.
- **The fix:** `features = ["float_roundtrip"]` on serde_json in `mycelium-core` and the root crate; feature
  unification carries it to every companion that links either (checked per package; `mycelium-wiki` without
  `control-plane` links neither and computes no digest; so does `mycelium-wiki` with `git-store` alone, which
  handles no floats). Gate: `scripts/check-serde-float-roundtrip.sh` (in
  `make check` and CI's clippy job), failing on origin/main's manifests and passing after.
- **Vector:** `tests/fixtures/possession/vector.json` gains the `digest_cases` entry `{"price":95728.27934372761}`,
  checked by Rust, jest and pytest.
- Pages: [security](../security.md) (the I3 paragraph), `docs/features/grants.md`.
