# Feature pages — one short, checked entry page per feature

**Status:** delivered, rev 0.14 (rev 0.14, 2026-11-12: F3 and F4 released in v2.40.0; 2026-11-08: F4 delivered — the first feature-pages pass run over every page and its findings closed in the same PR, §4.3; rev 0.12, 2026-11-07: F3 delivered — its fifth PR, eleven pages, the indexes gated, P7 decided; rev 0.11: F3's fourth PR — eleven pages; rev 0.10: F3's third PR — eleven pages; rev 0.9: F3's second PR — eleven pages; rev 0.8: F3's first PR — eleven pages and P4's anchors, gated; F3's count is the registry's 55, not the estimated 30 to 40; rev 0.7, the same day: F4's rule and skill change delivered, the pass pending — §4.3). Agreed with the maintainer on 2026-10-19; work began after v2.36.0 shipped.
**F1 is delivered** (PR #654): the template and three pilot pages, each independently reviewed against the code (two
rounds and a confirmation), and the template revised from them (§4.1). **F2 is delivered** (PR #655): the feature
registry and the gate, each check shown failing with a planted fault (§4.2). **F3 is delivered** (#725, #726, #730, #736 and this plan's rev 0.12; §4.4). **F4 is delivered** (§4.3): the fifth rule and the `/doc-coverage` pass are written, and the pass has run once with
its findings closed (2026-11-08).
Rev 0.2 answered the independent review of PR #649; rev 0.3 recorded what the pilots taught; rev 0.4 records the
decision on each (§4.1); rev 0.5 records F2 and its decisions (P3, P5); rev 0.6 records F2's third review round,
the confirmation, and its fixes (#655, §4.2); rev 0.7 records F4's first half (§4.3) and the decision from its review that, after F3
closes, a new feature lands with its page in the same PR (`page = "todo"` stays only for entries that predate
F3's close). Rev 0.8 records F3's first PR: eleven pages, P4's anchors and the gate's checks on them (§4.1 P4), and the
registry's count of 55 in place of the estimate. Rev 0.9 records F3's second PR: eleven pages for identity, transport, egress and durability. Rev 0.10 records F3's third: eleven pages for discovery, signals and coordination. Rev 0.11 records F3's fourth: eleven pages for acquiring and adapting capabilities. Rev 0.12 records F3's fifth and its close: eleven pages for tools, reasoning, companions and domains, the gate's check that the capability map and the front page list every page, P7's decision, and the row closed on evidence (§4.4). Rev 0.13 records F4's close: the first feature-pages pass, its record in `doc-coverage.md` § Feature pages, its findings closed, and the row closed on evidence (§4.3).

## 1 · The gap

A reader who wants one feature has no single page that says what the feature is, how to turn it on and
where to see it work. The [capability map](../capabilities.md) routes nine broad needs, such as *Constrain
actions* and *Coordinate work*, to guide chapters, examples and operations pages. It does not route
individual features. It has no column for the setting that enables a feature, and no plain one-paragraph
account of what each feature is.

The pieces exist, but they are scattered. Take the activation egress proxy. It is described in
[`unit-file.md`](../reference/unit-file.md), [guide 9](../guide/09-security.md), the
[crown-jewel runbook](../operations/crown-jewel.md), the concepts glossary, `deprecations.md` §51 and the
rule catalogue. Fleet-wide history limits and inference routing are sections of
[guide 20](../guide/20-authorising-actions.md), with glossary entries. None of the three has one page that
gathers these, and nothing checks that such a page exists or still agrees with the code.

## 2 · The page

Each feature gets one thin page, `docs/features/<feature>.md`, with these six sections in this order. A page
links to its sources and copies nothing from them, because copies are what drift.

1. **What it is.** Two or three plain sentences, and a link to the concept's entry in
   [`00-concepts.md`](../guide/00-concepts.md).
2. **When to use it, and when not.** One line each.
3. **Turn it on.** The settings that enable the feature, linked to their entries in
   [`configuration.md`](../reference/configuration.md) or [`unit-file.md`](../reference/unit-file.md). It
   also links to a configuration or unit file that a test loads. The page shows no snippet of its own.
4. **See it work.** A link to the feature's example in the [example index](../../examples/README.md), which
   keeps the run command and the prerequisites, as the capability map's maintainer note requires.
5. **What it guarantees, and what it does not.** The guarantee and rule ids, each linked to its catalogue,
   plus links to the plan row's *not built* items and the
   [what-is-proven](../operations/what-is-proven.md) ledger. Evidence status stays in the ledger.
6. **Go deeper.** The guide chapter, the operations runbook, the design record and the code.

The capability map becomes the index, and each of its rows lists its feature pages.

## 3 · Keeping the pages true

Three mechanisms keep the pages true, each covering a different kind of check.

| # | Mechanism | Checks |
|---|---|---|
| F-G | **A CI gate**, a sibling script of [`check-materials.py`](../../scripts/check-materials.py) and [`check-front-doors.py`](../../scripts/check-front-doors.py) (which checks the repository's entry pages — the name this plan avoids) that shares their link and anchor resolution | It reads a checked-in **feature registry**: every id from every source maps to a page, or to an exclusion with a stated reason, and the gate fails on any unmapped id. This is the pattern of the reachability registry and the lock-order table, so a new id cannot slip through by being absent from a hand list. **Sources:** the concepts glossary anchors in `00-concepts.md`, the guarantee catalogue, the rule catalogue, the unit-file sections, the Cargo features of `mycelium`, `mycelium-core`, `mycelium-wasm-host` and the companions (as built: every workspace crate's, implicit ones included), and — decided in F2 (§4.1 P3, §4.2) — the guarantees a companion registers in code and the workspace crates themselves. A glossary quick-reference row must carry an `<a id>`, and the unit-file keys are read from the code, so a source cannot hold a feature the registry does not see. **Many-to-one mapping is expected**, because most guarantee ids are settings of a feature. For example, `tls` maps to `mesh.tls`, `gw.tls` and `id.*`, and `[activation.confine.egress]` maps to `egress.credentials` and `prov.activation_egress`. **Stated exclusions:** build and test features (`cli`, `fuzz-internals`, `test-util`, `test-frame-filter`; `sim` only where it turns on a crate's test seams — see §4.2) and declaration vocabulary (`principal`, `[[capability]]`, `[[requirement]]`). **Each page is checked for:** all six sections, links that resolve, settings that exist in the reference, and an example listed in the example index with its matrix status (✓, ✓ᵖ or `·` — compiled in CI but not run, as for a browser or manual demo), so the gate does not require a CI run that cannot exist. |
| F-S | **[`/doc-coverage`](../../.claude/commands/doc-coverage.md) gains a feature-pages pass** | It covers the judgement a script cannot make: whether the description is still true of the code, whether the example demonstrates the feature rather than merely running, whether the *not built* links match the plan, and which features merged since the last pass lack a page. It already audits documentation against code, and its rule that "presence is not sufficiency" is the same test. The skill is read before it is changed. `/wiki-lint` gains no feature-pages pass. |
| F-P | **A fifth verification-policy rule**, in [`verification-policy.md`](../wiki/dev/testing/verification-policy.md), in CLAUDE.md's summary of it, and in the `/adversarial-review` checks | A PR that adds or changes a feature adds or updates its page and its registry entry, and the independent reviewer checks both. Drift is then caught at the PR, the same way rule 2 closes plan rows on evidence. Adding a rule to a policy marked non-negotiable is the maintainer's decision, agreed on 2026-10-19. |

## 4 · Delivery

| Row | Work | Exit |
|---|---|---|
| F1 — *delivered (#654): the template ([`docs/features/README.md`](../features/README.md), [`_template.md`](../features/_template.md)), revised from the pilots (§4.1), and the three pilots — [activation egress proxy](../features/activation-egress-proxy.md), [inference routing](../features/inference-routing.md) and [fleet-wide history limits](../features/fleet-history-limits.md) — each independently reviewed against the code (two rounds and a confirmation)* | The template and three pilot pages: the activation egress proxy (rows L and M), fleet-wide history limits (K2) and inference routing (R) | Each pilot page has an independent review against the code, and the template is revised from what the pilots show. |
| F2 — *delivered (#655): [`docs/features/registry.toml`](../features/registry.toml), [`scripts/check-feature-pages.py`](../../scripts/check-feature-pages.py) and its mutation suite [`scripts/test-check-feature-pages.py`](../../scripts/test-check-feature-pages.py); evidence in §4.2* | The feature registry and the gate (F-G) | The gate fails on an unmapped id, on a page with a missing section, on a dead link or setting, and on an example absent from the index. Each of these is shown failing with a planted fault. |
| F3 — *delivered: 55 pages in five PRs by capability-map row; the first (authority and the gateway, 11 pages, with P4's anchors) is this plan's rev 0.8 (#725); the second (identity, transport, egress and durability, 11 pages) rev 0.9 (#726); the third (discovery, signals and coordination, 11 pages) rev 0.10 (#730); the fourth (acquiring and adapting capabilities, 11 pages) rev 0.11 (#736); the fifth (tools, reasoning, companions and domains, 11 pages, with the indexes gated and P7 decided) rev 0.12; evidence in §4.4* | The remaining pages: 55. The plan estimated 30 to 40 before the registry existed; F2's seven sources, with the glossary rows and the crates its review added, left 55 features with `page = "todo"`, so the estimate is replaced by the registry's count (rev 0.8) | The gate is green and every capability-map row lists its pages. The map's maintainer note names the feature pages and the registry. |
| F4 — *delivered: the fifth rule (F-P) and the skill's feature-pages pass (F-S, Step 4b of [`/doc-coverage`](../../.claude/commands/doc-coverage.md)) 2026-11-07 (#724); the pass run once over every page and its findings closed 2026-11-08 (this plan's rev 0.13); evidence in §4.3* | The `/doc-coverage` pass (F-S) and the fifth rule (F-P) | The pass has been run once and its findings closed. The policy page, CLAUDE.md and `/adversarial-review` all state the rule, and "four rules" reads "five" wherever it appears. |

**Not in scope:** rewriting the guide chapters or runbooks the pages link to.

### 4.1 · Template revisions (F1)

What the three pilots taught, and the decision on each (F1's exit). P1–P8 came from the first two pilots, P9 from
the K2 page; the fixed-marker forms of P1, P2 and P9 were drafted by the independent review of #654. The adopted rows
are folded into the [front page](../features/README.md) and the [skeleton](../features/_template.md).

| # | Found | Revision | Decision |
|---|---|---|---|
| P1 | Inference routing has no configuration field or unit-file section: it is turned on in code (`reason_router_classified`, `DataClassPolicy`, `Rule::for_class`/`at_locality`, `ModelProfile::in_domain`). §2's *Turn it on* assumed a setting. | *Turn it on* for a feature enabled in code opens with the fixed sentence "This feature is turned on in code", then lists one item per line, its name in backticks linked to the file that defines it — the last path segment as `fn`, `struct`, `enum`, `trait` or `const` in the linked file — and ends with the test that runs that code: its name in backticks, a `fn <name>` in the linked file (checked pre-push), listed by CI's test universe and matched by no entry of `scripts/test-coverage-exceptions.txt` (checked in CI). A test that reads the page is preferred; a hand-kept copy (as `guide_20_routing_policy` is) is recorded as such. The F-G gate checks the sentence, each item's last path segment in its linked file, and the test as above. | **Adopted.** |
| P2 | Neither pilot has an example in the example index — both are shown end to end only by tests (`mycelium-wasm-host/tests/stem_sighup.rs` and an `activation::tests` case; `mycelium-reason/tests/gateway.rs`). | *See it work* opens with the fixed sentence "No runnable example exists" and links the end-to-end test: its name in backticks, a `fn <name>` in the linked file, listed by CI's test universe and matched by no entry of `scripts/test-coverage-exceptions.txt`, so it cannot name a test CI never runs. The feature registry records `example: none`, and the registry also fails if the example index later gains a row for a feature recorded as `example: none`. F3 may instead add examples. | **Adopted.** |
| P3 | `stem.activation_egress` and `stem.activation_confined` are registered by `mycelium-stem`, not the core, so they are not in the guarantee catalogue; there is nothing to link them to but `unit-file.md`'s prose and the code. | Either the guarantee catalogue gains the companion-registered guarantees, or §2 allows linking such an id to the page that states its states. The F-G registry's sources must include companion-registered guarantee ids either way, or these two are invisible to it. | **Adopted in its interim form:** a companion-registered id links to where its states are described. **Decided in F2: a sixth registry source read from code, not generation into the catalogue.** The catalogue is generated by `mycelium`'s own lib test from `core_guarantees()`, and `mycelium` cannot see the crates that depend on it; generating companion ids would need a second generator in each companion writing beside it, and the catalogue's completeness would then rest on each companion remembering to add one — the hand list the registry exists to replace. The gate instead reads every `GuaranteeDescriptor::new("<id>"` outside tests in every workspace crate, so a companion's new guarantee is unmapped the day it lands (plant `unmapped-companion-guarantee`). The pages keep the interim form's link. |
| P4 | Several targets have no per-entry anchor: the guarantee catalogue's descriptor table, the what-is-proven ledger's rows, `configuration.md`'s field table, and the plan rows (only §3.3 and §3.5 have anchors). A page can link only to the table and name the row. | Give the catalogues' rows, the ledger's rows and the configuration fields `<a id>` anchors (generated where the page is generated), so a page and the gate can point at one entry. Until then a page names the row beside the table link. | **Adopted. Delivered in F3's first PR:** the guarantee catalogue's generator (`catalogue_markdown`, `src/agent/guarantee.rs`) gives each descriptor row `<a id="<id>">`; each row of `configuration.md`'s field table carries `<a id="<field>">` in its second cell (the first is the name the gate and `doctor`'s table test read); each row of the what-is-proven ledger carries an `<a id>` named from its claim. The two hand-kept tables are anchored by hand, and the gate refuses a field row or a ledger row without its anchor (and a ledger anchor used twice). A page's link to a configuration field must point at that field's row, and a link to a catalogue entry at that entry's anchor, one id per link (`check_anchored_rows`, `check_page`; plants `config-link-to-another-field`, `config-link-to-the-table`, `guarantee-link-to-another-entry`, `rule-link-to-another-entry`, `catalogue-link-naming-two-ids`, `config-row-without-anchor`, `ledger-row-without-anchor`, `ledger-anchor-twice`, each passed by the gate before it). The rule catalogue already had one heading per rule. The plans' rows stay without anchors: a page links the section and names the row. |
| P5 | The two scripts F-G is to share resolution with do not cover the pages: `scripts/check-materials.py` resolves files only, not anchors, and its scope excludes `docs/features/`; `scripts/check-front-doors.py`'s `slugs` resolves heading anchors but not `<a id>` ones, so every glossary link (`00-concepts.md#activation`, `#data-class`, …) reads as dead to it. Checking the pilots' links with a resolver that does both found one dead anchor already in the repository (`unit-file.md` → `crown-jewel.md#credentials-attached-at-egress`; the heading's slug carries its suffix), fixed here. | F-G resolves anchors from headings **and** `<a id>`, and scopes `docs/features/`; the shared resolver gains `<a id>` rather than F-G inheriting either gap. | **Deferred to F2; delivered there:** `slugs` in `scripts/check-front-doors.py`, which the gate imports, now reads `<a id>`/`<a name>` anchors and reduces a heading's link and inline HTML as GitHub does; the gate resolves every link in `docs/features/` with it (plants `dead-anchor`, `dead-glossary-anchor`, `dead-link`). |
| P6 | Neither pilot has a design record; the plan row (post-360 L, M, R) is the record. | *Go deeper* says "no design record; the plan row is the record" when that is so, instead of leaving the slot empty. | **Adopted.** |
| P7 | The glossary has no entry for either feature by name: the egress proxy lives inside `#activation` and `#credential-binding`, and locality shares `#data-class`. | *What it is* may link more than one glossary entry. Whether each feature gets an entry of its own is F3's question, not the template's. | **Adopted. Decided in F3: no glossary entry per feature.** The glossary defines terms and the pages describe features, and an entry per feature would be a second copy of the page's *What it is*, which is what drifts. A reader reaches a page from the capability map and the front page, both gated to list every page; the registry is the gate's record, not a reader's route — it maps every glossary entry to a page so that no term goes without one, but the glossary itself links a page from only some of its rows (twelve at this rev), so *reach a feature from any of its terms* is not claimed. Linking each glossary row to its page is not built here. A feature with no term of its own — the egress proxy, locality — links the entries it is built from, as the pilots do. A new term earns an entry when a page, a guide chapter or a runbook needs to define it, and the gate then maps it. |
| P8 | Section 5 needs to say the headline limit (Landlock's open port; a declared, never detected class) or a reader leaves with the wrong idea, which strains *link, do not copy*. | Allow one short clause per headline limit in sections 2 and 5, with the link to the place that states it in full. The front page's *Link, do not copy* already says so. | **Adopted.** |
| P9 | K2 is turned on in code, but how it counts depends on configuration fields too (`control_max_staleness_ms`, `control_min_peers_heard`, `max_clock_drift_ms`, `tls`, `require_identity_proofs`, `consensus_require_electorate`). Its guide snippet has no test that reads or copies it, so the page names a test that builds the same policy itself. Writing *Turn it on* also showed that guide 20 did not say the exact scope needs a consensus listener on the voting nodes; fixed in guide 20 here (*Which electorate decides a seat*). | A configuration field is its own line, `name` in backticks linked to `configuration.md#the-fields`; the gate checks a row `| name |` exists in that table. A guide snippet with no test is recorded as such on the page, and the gap goes to the `/doc-coverage` pass (F-S) rather than being fixed on the feature page. | **Adopted.** |

### 4.2 · F2's exit, on evidence

Three rounds: the gate as first built, then the independent review of #655, which found that the invariant — every
feature has an id the registry must map — did not hold (a glossary row without an anchor, a crate without features
and a unit-file key without a heading were each invisible), that a typo in a registry key dropped a check, and that
seven branches survived being disabled; then its second pass, which found more escapes of the same invariant (a
companion guarantee built through a type alias or a qualified path, a unit-file field that is not plain `pub`, a
bold glossary row read as a group header) and four more branches no plant reached (the integration-test target,
`todo` without `planned`, the registry's type checks, an unknown top-level key); then a third, confirmation round
(2026-10-23), which confirmed every earlier closure for the forms it named and found the same invariant open at two
more edges — a glossary row written `|Term|` or indented, which the parser skipped before any check (one character
from the suite's own plant, and the same shape in the example-index parser), and a descriptor built inside an
`impl … for GuaranteeDescriptor` block or through `new` named as a function item — plus a comment that read as a
registration, a glob workspace member that crashed the gate, a bold row with an italic definition read as a group
header, and a `planned` page that already existed; its confirmation pass then found the comment blanking it had asked for
had no char-literal token (a regression, caught before merge) and an inherent `impl` spelling. Each is fixed at the root and planted below: each plant for a
new check was run against the gate before it and not caught by it (the round-3 plants: seven escapes and one
crash, recorded in the PR), and a mutation pass — every `if` forced false, every `errors.append` removed, every
`continue` and boolean `return` inverted, one at a time, 165 mutants over the second-round gate, and the third
round's own pass over every `errors.append` site — is killed by the suite except the sixteen stated under the table.

| Promise | Delivered by | Shown failing (plant in `scripts/test-check-feature-pages.py`) |
|---|---|---|
| Every id of every source maps to a page or an exclusion with a reason; the gate fails on an unmapped id | `check_registry` over `source_ids` (seven sources); `docs/features/registry.toml` | `unmapped-concept`, `unmapped-cargo-feature`, `implicit-cargo-feature`, `unmapped-crate`, `unmapped-companion-guarantee`; also `stale-registry-id`, `stale-link`, `mapped-twice`, `exclusion-without-reason`, `feature-without-page` |
| A source cannot hold a feature the registry does not see | `concept_ids` (every quick-reference row anchored, a row being any line whose stripped text starts with `\|` — `table_cells`; `is_group_header` admits only a four-cell row with a bold label, empty kind and demo cells, and a one-line cell that is empty or wholly italic *and* carries a `(#…)` link), `unit_ids` (keys from `NodeCapabilityConfig`'s fields of any visibility and its confine/egress tables, checked against the headings both ways), `companion_guarantee_ids` (comments blanked first, by a tokenizer that keeps string *and char* literals; a non-literal id, an import alias, a type alias, a qualified-path call, a struct literal, an `impl … for GuaranteeDescriptor` block, an inherent `impl` and `new` named without its call refused — the defining file's literals and its own `impl` excepted; test modules skipped by a brace match that skips strings, chars and comments) | `glossary-row-without-anchor`, `glossary-row-tight`, `glossary-row-indented`, `parser-guard-glossary`, `glossary-bold-row-short`, `glossary-bold-row-with-text`, `glossary-bold-row-italic-no-link`, `unit-key-without-heading`, `restricted-unit-field`, `private-unit-field`, `parser-guard-unit-code`, `unit-heading-without-key`, `unit-subtable-gone`, `non-literal-guarantee-id`, `aliased-descriptor`, `type-alias-descriptor`, `qualified-path-descriptor`, `descriptor-struct-literal`, `impl-for-descriptor`, `inherent-impl-descriptor`, `inherent-impl-lifetime`, `inherent-impl-where`, `descriptor-fn-item`, `char-literal-before-comment` (the confirmation pass's regression: a `'"'` opened a pseudo-string and a later `/*` in a string blanked a registration), `early-test-module`, `brace-in-string`; and what it must not read, each a positive case: `fenced-unit-heading`, `descriptor-in-test-file`, `descriptor-in-comment`, `nested-test-module`, `glob-workspace-member` (a glob member is expanded as cargo expands it) |
| The registry says what it means | `check_shape`: a key outside the known set, at the top or in an entry, or a value of the wrong type, is refused; `check_registry`: a `todo` page names its `planned` one, and not one that is already a feature's page | `unknown-registry-key`, `unknown-top-level-key`, `list-key-not-a-list`, `name-not-a-string`, `todo-without-planned`, `planned-names-existing-page` |
| A registry page that does not exist, a page not in the registry, two features on one page and a subdirectory fail | `check_registry` | `registry-page-missing`, `page-not-in-registry`, `two-features-one-page`, `subdirectory` |
| A page with a missing section fails (all six, in order, by heading) | `check_page`, `SECTIONS` | `missing-section`, `sections-out-of-order` |
| A dead link fails, heading slugs and `<a id>` both (P5); a link the resolver cannot read is refused | `check_links` with front-doors' `resolve`/`slugs`; `UNREADABLE_LINKS` | `dead-anchor`, `dead-glossary-anchor`, `dead-link`, `reference-style-link`, `titled-link`, `a-href`; `fenced-page-heading` and `external-link` pass |
| A dead setting fails: a code item that is not defined in its file (P1), a configuration field with no row (P9) | `check_page` (`defines`, `config_fields`) | `absent-fn`, `absent-qualifier`, `dead-code-item-link`, `in-code-without-item`, `missing-config-row`, `parser-guard-fields` |
| A named test is a `#[test]` `fn` in its linked file and not excepted (P1, P2); in CI, executed in that file's target | `named_tests`, `defines_test`, `excepted`; `check_executed` (`executed_in`) in the `test-coverage` job | `absent-test`, `absent-test-in-first-paragraph`, `short-test-absent`, `not-a-test`, `none-names-no-test`, `test-without-file`, `excepted-test`, `in-code-without-test`, `turn-on-name-without-file` (passes), `test-not-executed`, `script-key-not-a-run`, `test-in-wrong-target` (a `src/` test), `integration-test-in-wrong-binary` (a `tests/<stem>.rs` test) (with `executed-baseline`) |
| An example absent from the index or without a CI status fails; an index row for an `example: none` feature fails (P2), however the row is spaced | `check_page`, `check_examples` (`example_rows` reads rows through `table_cells`) | `example-absent-from-index`, `example-missing`, `example-row-without-status`, `see-without-index-link`, `example-for-none-feature`, `example-row-tight`, `none-without-sentence`, `parser-guard-matrix`; the example branch's positive case is `example-baseline`, a planted page with a real example |
| Every page links the ids the registry gives it | `links_id` | `concept-not-linked`, `guarantee-not-linked`, `crate-not-linked` (with `crate-linked`) |

**The mutation pass's survivors (16 of 165), each for a stated reason.** The empty-log guard of `check_executed`
(a fetch that saved nothing; planting it needs an empty CI download, and the job fails on it anyway); the
`__main__` block's four branches (the CLI, run by `make check` and CI, not by the suite); six that cannot be
reached from what the gate is given — `defines_test` walking off the top of a file, `links_id`'s unknown source
(the sources are fixed), `executed_in` on a key that is not `rust …`, has fewer than three parts, or names a file
outside `src/` and `tests/` (the coverage scan produces none of these for a named test); and five equivalent
mutants — the `continue` after a fence line or after an error already appended, and the external-URL skip, which
`resolve` also passes.

**Not built in F2:** per-entry anchors for the catalogues, the ledger and the configuration table (P4, F3's); the
capability map's maintainer note naming the registry (F3's exit). **What a page's prose claims is not checked** by
the gate — that the description is still true of the code, that the example demonstrates the feature — it is the
F-S `/doc-coverage` pass (F4). **Still name-level:** a Cargo id is linked when the page names the feature in
backticks and the crate (any crate but `mycelium`); a dotted configuration sub-field has no row of its own; a
`src/` test is matched in CI by its crate and name, not its module path, because `#[path]` makes the module differ
from the file (`fleet_history_tests.rs` runs as `fleet_history::tests`); a nested unit-file table other than
`[activation.confine]` and `[activation.confine.egress]` is a row of its parent's table, not a source id — those two
are a hand list (`UNIT_SUBTABLES`), so a nested table added in code is not a source id until it is added there;
deriving them from the structs' table-typed fields would make every nested struct (a probe, a schema) a heading
the unit-file reference does not have, so it waits on F3 deciding which nested tables a page names. **The descriptor scan
reads `src/` only:** a `GuaranteeDescriptor` built in a crate's `examples/`, `benches/` or `build.rs` is not a
source id, because none of those is a shipped surface of the crate — a demo that registered one would be registering
it at a node the demo itself runs. **Not added: a stem-side Rust test** that every registered id appears in the
registry. With a non-literal id, an import or type alias, a qualified-path call, a struct literal, an `impl … for`
block and `new` named without its call refused, the gate reads every registration from the same literal such a test
would — a claim the third round narrowed twice before it held, which is the argument for the test. The cases left
are a descriptor built inside a `macro_rules!` expansion whose id is a macro argument, which no crate does, and
whatever spelling the next round finds; the test would catch both, at the cost of a wasmtime build, and F3 should
add it if a fourth spelling turns up. **A departure from §3's stated exclusions:**
`mycelium/sim` and `mycelium-core/sim` map to the replay page rather than to an exclusion, because `sim` is also
what makes the node binary record a replay bundle; `mycelium-wasm-host`'s `sim`, which only turns on that crate's
test seams, is excluded.

**Links to re-point at release.** The K2 page links `deprecations.md` §55 and §56 by their headings' anchors, which
carry *unreleased*; the release that renames the headings must re-point those links in
`docs/features/fleet-history-limits.md` (the gate fails on the stale anchor until it does).

### 4.3 · F4's exit, on evidence

| Promise (quoted) | Delivered by |
|---|---|
| F-P: *"A fifth verification-policy rule, in `verification-policy.md`, in CLAUDE.md's summary of it, and in the `/adversarial-review` checks"* | `docs/wiki/dev/testing/verification-policy.md` § The five rules, rule 5, and § Where it is enforced; `CLAUDE.md` § Verification policy, rule 5; `.claude/commands/adversarial-review.md` check 7. Also the PR template's field 5, `CONTRIBUTING.md`, `docs/wiki/AGENTS.md` and `docs/wiki/dev/testing/testing.md`. |
| F-P: *"A PR that adds or changes a feature adds or updates its page and its registry entry, and the independent reviewer checks both"* | the rule's text in each of those places, with the same two exceptions: a page the change leaves true (the PR says why), and a `todo` entry that predates F3's close. The gate sees only its seven id sources (`SOURCES`, `scripts/check-feature-pages.py`), so for a configuration field, a route or an SDK verb the reviewer is the only check — stated in the rule, check 7, the template and the policy page's *What it does not promise*. |
| F-S: *"`/doc-coverage` gains a feature-pages pass … whether the description is still true of the code, whether the example demonstrates the feature rather than merely running, whether the* not built *links match the plan, and which features merged since the last pass lack a page"* | `.claude/commands/doc-coverage.md` Step 4b, its four questions; the first pass's baseline is F2's merge (#655), and it is exempt from Step 0's no-diff stop. *"The skill is read before it is changed"*: read in full first. *"`/wiki-lint` gains no feature-pages pass"*: unchanged. |
| F4 exit: *"The pass has been run once and its findings closed"* | run 2026-11-08 over all 73 pages, with the method limit its record states (one auditor, not Step 3's; the PR's independent review the check): its record is [`doc-coverage.md` § Feature pages](../analysis/doc-coverage.md#feature-pages) — the method, a verdict for every page (50 Clear, 23 Thin, 3 Missing) and the next pass's baseline. **Closed:** every Thin page fixed and every Missing one written in the same PR (service calls, the Eve loader, the Ops Console — each registered, gated and on both indexes), and the cookbook snippets the pass found not compiling; **answered, not fixed:** P1's test form is Rust-only, so an SDK feature's page names its jest file; #734 and #738, open, update their own pages (#738 removes the three known-gap sentences); the pass's method limit, stated in the record, answered by the PR's independent review. |
| F4 exit: *"The policy page, CLAUDE.md and `/adversarial-review` all state the rule, and 'four rules' reads 'five' wherever it appears"* | the three, above. A case-insensitive grep for *four rules*, *4 rules* and *four verification*: every statement of the current policy updated; the v2.26.0 release entries (`CLAUDE.md`, `ROADMAP.md`, `docs/wiki/wiki.md`), `CHANGELOG.md` and the 2026-10-06 log left as dated records; the knowledge layer's, the detectors' and the UI example contract's "four rules" are other rule sets (#724). |

### 4.4 · F3's exit, on evidence

| Promise (quoted) | Delivered by |
|---|---|
| F3: *"The remaining pages: 55"* | 55 pages in five PRs, eleven each (#725, #726, #730, #736 and the fifth); `check-feature-pages.py`'s summary reads `0 todo` for every source and *0 ids await a page*, and `registry.toml` holds no `page = "todo"`. |
| F3 exit: *"The gate is green"* | `python3 scripts/check-feature-pages.py` → *0 failures*, in `make check` and CI; its mutation suite passes with the five cases added here. |
| F3 exit: *"every capability-map row lists its pages"* | each row of [`docs/capabilities.md`](../capabilities.md) names its pages; **gated** from this PR — `check_indexes` fails on a registered page that no row of the map's table links **in its mechanisms column** (the second, where a row lists its pages), or that no row of the front page's *The pages* table names **as its first cell** (plants `page-not-on-map`, `page-not-on-front-page`, `parser-guard-front-page`, and — each passed by the substring check #737's first revision had — `map-link-in-another-column`, a page linked only from a row's *Runnable starting point*, and `front-page-link-in-another-row`, a page linked only from another row's description). The ten pages that predate F3 and had no front-page row (adapter contract, context selection, the causal exposure policy, grants, the multi-domain profile, recurring work, selective recovery, the side-effect contract, span export, `test --faults`) have one. |
| F3 exit: *"The map's maintainer note names the feature pages and the registry"* | the note under [*Evidence and next steps*](../capabilities.md#evidence-and-next-steps) names `features/`, `features/registry.toml` and the gate. |
| §4.1 P7: *"Whether each feature gets an entry of its own is F3's question"* | decided, P7's row above: no entry per feature. |
| §4.2: *"it waits on F3 deciding which nested tables a page names"* | decided: none beyond the two in `UNIT_SUBTABLES`. The pages that name a nested table (confined activations, the activation egress proxy) name `[activation.confine]` and `[activation.confine.egress]`, which are those two; every other nested table is described on its parent's page, as `unit-file.md` does. |
| §4.2: *"F3 should add it if a fourth spelling turns up"* | none turned up across F3's five PRs and their reviews, so the stem-side Rust test is **not added**. |

**What F3's reviews found beyond the pages,** each fixed in the PR that found it: rule descriptors whose symbol, tests or
outcomes did not match the code (`provider.enforcement`, `kv.expiry`, `signal.suppression`, `cap.match`,
`kv.propagation`, `prov.presence_floor`, `prov.provenance`, `prov.promotion`, `prov.rights_admission`, each with its
revision bumped), stale TTL claims in the guide and the SDK READMEs (the KV has no per-entry TTL), an object-store
`WikiStore` the companions runbook and three doc comments described as existing, and two code defects stated on their
pages as known gaps for a separate PR (`[hosts].kinds` does not keep components out; the presence floor can be stalled
by an untrusted line). **Not built at F4's close, built since (2026-12-23, #1147):** the gate refused
`page = "todo"` only without a `planned` page — rev 0.7's decision that a new feature lands with its page was the
reviewer's to hold under F-P; the gate now refuses every `todo` entry and the `planned` key. **Not built:** a page's
prose is checked by review and F4's pass, not by the gate.
