#!/usr/bin/env bash
# Planted-file checks for check-sim-seams.sh: its timer-alias recognition (#602's re-review, finding 7)
# and its test-item skip (post-360 row J).
# Each plant imports tokio's timer module under an alias in one spelling and calls it once; the gate
# must count the call (one site; two where the import line is itself a `tokio::time::` site).
# `GATE=<path>` runs the plants against another copy of the gate (how the old one was seen failing). A form the gate cannot see fails here, not silently in a scan.
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
fail=0
GATE="${GATE:-scripts/check-sim-seams.sh}"
plant() {
  local name="$1" body="$2" want="${3:-1}"
  printf '%s\n' "$body" > "$dir/$name.rs"
  local n
  n=$(bash "$GATE" --count "$dir/$name.rs")
  if [ "$n" != "$want" ]; then
    echo "FAIL $name: counted $n, expected $want"
    fail=1
  else
    echo "ok   $name"
  fi
}
# The operating system's generator (#806's second confirm round, D6): a draw is a nondeterministic input, so an
# unrouted one must be counted. (A routed one — inside `sim_seam::input` — is counted too, and sits in the baseline.)
plant os_rng           $'fn f() { let mut b = [0u8; 16]; rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut b); }'
# The same source under the names it has since ed25519-dalek 3 (rand_core 0.10 has no `OsRng`; 2026-12-06): getrandom's
# functions and its `SysRng`. Production goes through `sim_seam::os_random_fill`, which the gate exempts with the seam.
plant os_getrandom     $'fn f() { let mut b = [0u8; 16]; getrandom::fill(&mut b).unwrap(); }'
plant os_sys_rng       $'fn f() -> u64 { rand_core::TryRng::try_next_u64(&mut getrandom::SysRng).unwrap() }'
# The door itself (#915's review, M1): `sim_seam::os_random_*` and `generate_signing_key` are not replay seams, so a
# new caller is a new unreplayable draw and must move the baseline in the open, like a direct `getrandom::` call.
plant os_door_u64      $'pub fn planted_draw() -> u64 { mycelium_core::sim_seam::os_random_u64().unwrap() }'
plant os_door_fill     $'fn f() { let mut b = [0u8; 16]; crate::sim_seam::os_random_fill(&mut b).unwrap(); }'
plant os_door_key      $'fn f() { let _ = sim_seam::generate_signing_key(); }'
plant top_alias        $'use tokio::time as tt;\nfn f() { let _ = tt::sleep(d); }'
plant pub_use_alias    $'pub use tokio::time as tt;\nfn f() { let _ = tt::sleep(d); }'
plant grouped_inline   $'use tokio::{time as tt, io};\nfn f() { let _ = tt::sleep(d); }'
plant grouped_lines    $'use tokio::{\n    io::{AsyncWriteExt, BufWriter},\n    time as ttime,\n};\nfn f() { let _ = ttime::timeout(d, x); }'
plant nested_group     $'use tokio::{io::{self, BufReader}, sync::{mpsc, time as tt}};\nfn f() { let _ = tt::interval(d); }'
# The `use tokio::time::{…}` line is itself a `tokio::time::` site, so these two count 2: the
# import and the call.
plant self_alias       $'use tokio::time::{self as t, Duration};\nfn f() { let _ = t::sleep(d); }' 2
plant self_alias_lines $'use tokio::time::{\n    self as t,\n    Duration,\n};\nfn f() { let _ = t::Instant::now(); }' 2
plant pub_crate_use    $'pub(crate) use tokio::{time as tt};\nfn f() { let _ = tt::sleep(d); }'
# The test-item skip (post-360 row J, 2026-10-12; the shape check-kv-namespaces.sh took from #591's
# review). Until then the skip ran from a `#[cfg(test)]` to the next column-0 `}`, so the first three
# hid the production call after them (the old gate counted 0, 1, 0): a one-line `mod x;`, a test-only
# method inside an `impl` (the live case — `src/consensus.rs`'s `shrink_acceptor_for_test` hid five
# timer sites from #600 until this fix), a test module closing its braces on its own line.
# `skip_more_attrs` passes on every version (a regression guard, not a found bug) and
# `skip_whole_module` is the control: a test module is still skipped whole.
plant skip_oneline_mod  $'#[cfg(test)]\nmod tests;\npub fn production() { let _ = std::time::Instant::now(); }'
plant skip_indented_fn  $'pub struct S;\nimpl S {\n    #[cfg(test)]\n    fn test_only(&self) { let _ = std::time::Instant::now(); }\n    pub fn production(&self) { let _ = std::time::Instant::now(); }\n}\npub fn after_impl() { let _ = std::time::Instant::now(); }' 2
plant skip_oneline_body $'#[cfg(all(test, feature = "x"))]\nmod tests { fn t() { let _ = std::time::Instant::now(); } }\npub fn production() { let _ = std::time::Instant::now(); }'
plant skip_more_attrs   $'#[cfg(test)]\n#[allow(dead_code)]\nmod tests {\n    fn t() { let _ = std::time::Instant::now(); }\n}\npub fn production() { let _ = std::time::Instant::now(); }'
# ...and a test module is still skipped whole, braces inside its string literals notwithstanding.
plant skip_whole_module $'#[cfg(test)]\nmod tests {\n    const S: &str = "}";\n    fn t() { let _ = std::time::Instant::now(); }\n}' 0
# A `#[cfg(test)]` on a comma-terminated element — a struct field, an enum variant, a match arm, a
# struct-literal field — has neither a `;` nor a body, so a skip that ends only at those ran on into
# the next item (row J's adversarial review, finding 1: `mycelium-core/src/signal.rs`'s `#[cfg(test)]
# trim_hook` field, #602, hid all of production `impl SignalLog` — three `Instant::now` sites). A last
# field with no comma ends at the enclosing `}`.
plant skip_field          $'pub struct S {\n    #[cfg(test)]\n    hook: u8,\n}\nimpl S { pub fn f(&self) { let _ = std::time::Instant::now(); } }'
plant skip_last_field     $'pub struct S {\n    #[cfg(test)]\n    hook: u8\n}\npub fn f() { let _ = std::time::Instant::now(); }'
plant skip_enum_variant   $'pub enum E {\n    #[cfg(test)]\n    Probe,\n    Live,\n}\npub fn f() { let _ = std::time::Instant::now(); }'
plant skip_match_arm      $'fn f(x: u8) -> u8 {\n    match x {\n        #[cfg(test)]\n        0 => 0,\n        _ => { let _ = std::time::Instant::now(); 1 }\n    }\n}'
plant skip_literal_field  $'fn f() -> S {\n    S {\n        #[cfg(test)]\n        hook: 0,\n        at: std::time::Instant::now(),\n    }\n}'
# Brace counting must not see a brace inside a block comment or a raw string with an interior quote
# (finding 3), or a test module's skip ends early and swallows production code — or, as here, never
# ends at all.
plant skip_block_comment  $'#[cfg(test)]\nmod tests {\n    /* { */\n    fn t() {}\n}\npub fn f() { let _ = std::time::Instant::now(); }'
plant skip_raw_string     $'#[cfg(test)]\nmod tests {\n    const R: &str = r#"a " {"#;\n}\npub fn f() { let _ = std::time::Instant::now(); }'
# A bare `fs` inside a grouped `use std::{…}` / `use tokio::{…}` makes `fs::read(…)` a filesystem call
# the qualified `std::fs::` / `tokio::fs::` patterns never see (2026-11-12: `mycelium-core/src/tls.rs`'s
# `use std::{fs, path::Path, sync::Arc};` hid its TLS identity I/O, and `config.rs`'s grouped `fs` its
# config-file read). The import line itself enables nothing and is not counted.
plant fs_grouped_inline  $'use std::{fs, path::Path, sync::Arc};\nfn f() { let _ = fs::read(p); }'
plant fs_grouped_lines   $'use std::{\n    collections::HashMap,\n    fs,\n    path::Path,\n};\nfn f() { let _ = fs::write(p, b); }'
plant fs_nested_group    $'use std::{io, fs, path::{Path}};\nfn f() { let _ = fs::read_to_string(p); }'
plant fs_nested_deeper   $'use tokio::{io::{self, BufReader}, sync::{mpsc}, fs};\nfn f() { let _ = fs::read(p); }'
plant fs_pub_use         $'pub use std::{fs, io};\nfn f() { let _ = fs::remove_file(p); }'
plant fs_pub_crate_use   $'pub(crate) use tokio::{\n    fs,\n};\nfn f() { let _ = fs::create_dir_all(p); }'
# The `fs::{self, …}` import line is itself an `fs::` site here, so this counts 2, as `self_alias` does.
plant fs_self_group      $'use std::{fs::{self, File}, io};\nfn f() { let _ = fs::rename(a, b); }' 2
# #765's review: `self` need not come first in the `fs::{…}` group (F2), and `fs::{self as X}` names the
# module `X` (F3), as `time::{self as X}` does. The first and third count 2 (the import line is itself a site:
# `fs` is in scope, or it spells `tokio::fs::`); the second only 1, since only `sfs` is in scope.
plant fs_self_not_first  $'use std::{fs::{File, self}, io};\nfn f() { let _ = fs::read(p); }' 2
plant fs_self_alias      $'use std::{fs::{self as sfs, File}, io};\nfn f() { let _ = sfs::read(p); }'
plant fs_self_alias_top  $'use tokio::fs::{\n    File,\n    self as tfs2,\n};\nfn f() { let _ = tfs2::read(p); }' 2
plant fs_module_use      $'use std::fs;\nfn f() { let _ = fs::read(p); }'
plant fs_indented_use    $'mod imp {\n    use std::{fs, sync::Arc};\n    fn f() { let _ = fs::read(p); }\n}'
# Negatives: no std/tokio `fs` in scope, so a bare `fs::` is a local module — and a qualified site is
# not counted twice through the alias.
plant fs_neg_local_mod   $'use std::{fmt};\nmod fs { pub fn read() {} }\nfn f() { crate::fs::read(); self::fs::read(); }' 0
plant fs_neg_not_top      $'use std::{sync::{fs}, io};\nfn f() { let _ = fs::read(p); }' 0
plant fs_neg_path_only   $'use std::{fs::File, io};\nfn f() { let _ = File::open(p); }' 0
plant fs_neg_other_crate $'use mylib::{fs, io};\nfn f() { let _ = fs::read(p); }' 0
plant fs_no_double_count $'use std::{fs, io};\nfn f() { let _ = std::fs::read(p); }'
exit $fail
