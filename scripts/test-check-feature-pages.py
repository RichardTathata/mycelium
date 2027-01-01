#!/usr/bin/env python3
"""Mutation checks: each fault planted in the repository's own text must fail the feature-pages gate, and the
unmutated repository must pass it. A planted page (one with a real example) exercises the example branch, which no
page in the repository takes yet. --list: its cases."""
import concurrent.futures
import importlib.util
import multiprocessing
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

# Verification policy rule 3: each case prints `@@case@@ <suite>::<case>` as it starts; --list names them all.
SUITE = 'scripts/test-check-feature-pages.py'
CASES = ['baseline', 'example-baseline',
         # text the gate must not read as a source or a fault (each a positive baseline)
         'fenced-unit-heading', 'fenced-page-heading', 'external-link', 'descriptor-in-test-file',
         'nested-test-module', 'turn-on-name-without-file', 'crate-linked', 'glob-workspace-member', 'descriptor-in-comment',
         'example-by-its-name',
         # (a) the sources and the registry
         'unmapped-concept', 'glossary-row-without-anchor', 'glossary-row-tight', 'glossary-row-indented', 'parser-guard-glossary',
         'glossary-bold-row-short', 'glossary-bold-row-with-text', 'glossary-bold-row-italic-no-link',
         'unmapped-cargo-feature', 'implicit-cargo-feature',
         'unmapped-crate', 'unmapped-companion-guarantee', 'non-literal-guarantee-id', 'aliased-descriptor',
         'type-alias-descriptor', 'qualified-path-descriptor', 'descriptor-struct-literal', 'impl-for-descriptor', 'inherent-impl-descriptor', 'inherent-impl-lifetime', 'inherent-impl-where', 'descriptor-fn-item', 'char-literal-before-comment',
         'early-test-module', 'brace-in-string', 'unit-key-without-heading', 'restricted-unit-field',
         'private-unit-field', 'parser-guard-unit-code', 'unit-heading-without-key',
         'unit-subtable-gone', 'stale-registry-id', 'stale-link', 'mapped-twice', 'exclusion-without-reason',
         'unknown-registry-key', 'unknown-top-level-key', 'list-key-not-a-list', 'name-not-a-string',
         'watch-not-a-list', 'id-not-a-string', 'reason-not-a-string',
         'feature-without-page', 'todo-page', 'todo-page-with-planned', 'planned-key',
         'plans-not-a-list', 'plan-absent', 'plan-anchor-absent', 'plan-row-absent',
         # (b) pages and the registry
         'page-not-in-registry', 'registry-page-missing', 'two-features-one-page', 'subdirectory',
         # (c) sections
         'missing-section', 'sections-out-of-order',
         # (d) links
         'dead-anchor', 'dead-glossary-anchor', 'dead-link', 'reference-style-link', 'titled-link', 'a-href',
         # (e) code items
         'absent-fn', 'library-file-by-its-name', 'absent-qualifier', 'dead-code-item-link', 'in-code-without-item',
         # (f) configuration fields
         'missing-config-row', 'parser-guard-fields',
         # P4: a link names one entry and points at its anchor; the hand-kept rows carry theirs
         'config-link-to-another-field', 'config-link-to-the-table', 'guarantee-link-to-another-entry',
         'rule-link-to-another-entry', 'catalogue-link-naming-two-ids', 'config-row-without-anchor',
         'ledger-row-without-anchor', 'ledger-anchor-twice',
         # (g) tests
         'absent-test', 'absent-test-in-first-paragraph', 'short-test-absent', 'not-a-test', 'none-names-no-test', 'test-without-file',
         'excepted-test', 'in-code-without-test', 'test-not-executed', 'script-key-not-a-run', 'test-in-wrong-target', 'integration-test-in-wrong-binary',
         'executed-baseline', 'bin-test-executed', 'bin-test-in-library-target', 'adapter-test-not-executed', 'adapter-executed-baseline',
         'adapter-row-missing', 'adapter-carried-without-test', 'adapter-test-not-in-file', 'adapter-cell-vocabulary',
         # (h) examples
         'example-for-none-feature', 'example-row-tight', 'example-absent-from-index', 'example-missing', 'example-row-without-status',
         'see-without-index-link', 'none-without-sentence', 'parser-guard-matrix',
         # (i) the page links its ids
         'concept-not-linked', 'guarantee-not-linked', 'crate-not-linked',
         # (j) the capability map and the front page list every page
         'page-not-on-map', 'page-not-on-front-page', 'parser-guard-front-page',
         'map-link-in-another-column', 'front-page-link-in-another-row']
if sys.argv[1:] == ['--list']:
    for c in CASES:
        print(f'@@case-list@@ {SUITE}::{c}')
    sys.exit(0)


def case(name):
    assert name in CASES, name
    print(f'@@case@@ {SUITE}::{name}', flush=True)
    RUNNING[:] = [name]


RUNNING = ['']

spec = importlib.util.spec_from_file_location('feature_pages', Path(__file__).with_name('check-feature-pages.py'))
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
original_read = Path.read_text
original_entries = module.feature_entries
original_exists = module.page_exists
original_resolve = module.resolve
ROOT = module.ROOT
FLEET = 'docs/features/fleet-history-limits.md'
ROUTING = 'docs/features/inference-routing.md'
REG = 'docs/features/registry.toml'
PLANTED = 'planted-example.md'

# A page with a real example: hello_mesh, a row of the capability matrix.
EXAMPLE_PAGE = """# Planted example

## What it is

A page the mutation suite plants, so the gate's example branch runs.

## When to use it, and when not

- **Use it when** testing the gate.
- **Not when** reading the docs.

## Turn it on

- [`tls`](../reference/configuration.md#tls).

## See it work

[`hello_mesh`](../../examples/README.md#the-capability-matrix) in the example index.

## What it guarantees, and what it does not

Nothing.

## Go deeper

Nothing.
"""
EXAMPLE_ENTRY = f'[[feature]]\nname = "Planted example"\npage = "{PLANTED}"\nexample = "hello_mesh"\nids = []\n\n'


def run(edits=None, pages=None, dirs=()):
    """The gate's errors with `edits` ({path: [(old, new)]}) applied as it reads, `pages` ({name: text}) added to
    docs/features/, and `dirs` added as subdirectories there."""
    texts = {}
    for relative, replacements in (edits or {}).items():
        target = (ROOT / relative).resolve()
        text = original_read(target)
        for old, new in replacements:
            assert old in text, f'fixture no longer matches: {relative}: {old!r}'
            text = text.replace(old, new, 1)
        texts[target] = text
    for name, text in (pages or {}).items():
        texts[(ROOT / module.FEATURES / name).resolve()] = text

    def read(path, *args, **kwargs):
        resolved = Path(path).resolve()
        return texts[resolved] if resolved in texts else original_read(path, *args, **kwargs)

    def entries(root):
        extra = [(root / module.FEATURES / n, False) for n in (pages or {})]
        return original_entries(root) + extra + [(root / module.FEATURES / d, True) for d in dirs]

    def exists(root, page):
        return page in (pages or {}) or original_exists(root, page)

    def resolve(root, rel, url):  # a planted page is a link target too
        return (None, None) if url.split('#')[0] in (pages or {}) else original_resolve(root, rel, url)
    with patch.object(Path, 'read_text', read), patch.object(module, 'feature_entries', entries), \
            patch.object(module, 'page_exists', exists), patch.object(module, 'resolve', resolve):
        return module.check(ROOT)


# Each case reads the whole tree again and none reads another's, so they run beside each other. The workers are forked, so that they
# have `run` and the gate as they stand here; `settle` at the end asks every one.
POOL = concurrent.futures.ProcessPoolExecutor(mp_context=multiprocessing.get_context('fork'))
PENDING = []


def fails(expected, edits=None, pages=None, dirs=()):
    PENDING.append((RUNNING[0], POOL.submit(run, edits, pages, dirs), expected))


def passes(edits=None, pages=None):
    PENDING.append((RUNNING[0], POOL.submit(run, edits, pages), None))


def settle():
    for name, pending, expected in PENDING:
        errors = pending.result()
        if expected is None:
            assert errors == [], (name, errors)
        else:
            assert any(expected in error for error in errors), (name, expected, errors)
    POOL.shutdown()


def with_example(page_edits=(), reg_edits=(), other=None):
    """Edits that plant the example page (with its own replacements) and its registry entry."""
    page = EXAMPLE_PAGE
    for old, new in page_edits:
        assert old in page, old
        page = page.replace(old, new, 1)
    edits = {REG: [('# The feature registry', EXAMPLE_ENTRY + '# The feature registry'), *reg_edits],
             'docs/capabilities.md': [(', [skills](features/skills.md)',
                                       f', [planted](features/{PLANTED}), [skills](features/skills.md)')],
             'docs/features/README.md': [('| [Skills](skills.md) |', f'| [Planted]({PLANTED}) | planted | none |\n| [Skills](skills.md) |')]}
    edits.update(other or {})
    return edits, {PLANTED: page}


case('baseline')
assert module.check(ROOT) == [], module.check(ROOT)
case('example-baseline')
edits, pages = with_example()
assert run(edits, pages) == [], run(edits, pages)

# Text the gate must not read: a heading inside a code fence, an external link, a descriptor in a test file.
case('fenced-unit-heading')
passes({'docs/reference/unit-file.md': [('\n## `[[serve]]`\n', '\n```toml\n## `[[planted]]`\n```\n\n## `[[serve]]`\n')]})
case('fenced-page-heading')
passes({FLEET: [('\n## Go deeper\n', '\n```text\n## Not a section\n```\n\n## Go deeper\n')]})
case('external-link')
passes({FLEET: [('\n## Go deeper\n', '\nSee also [a specification](https://example.org/spec).\n\n## Go deeper\n')]})
case('descriptor-in-test-file')
passes({'src/agent/fleet_history_tests.rs': [('#[tokio::test(flavor = "multi_thread", worker_threads = 8)]\nasync fn the_tally_scope',
                                              'fn planted() { let _ = GuaranteeDescriptor::new(PLANTED_ID, 1); }\n\n'
                                              '#[tokio::test(flavor = "multi_thread", worker_threads = 8)]\nasync fn the_tally_scope')]})
case('nested-test-module')
passes({'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\n#[cfg(test)]\nmod outer {\n    #[cfg(test)]\n    mod inner {}\n'
                                                 '    fn planted() { let _ = GuaranteeDescriptor::new(PLANTED_ID, 1); }\n}\n')]})
case('turn-on-name-without-file')
edits, pages = with_example([('- [`tls`](../reference/configuration.md#tls).\n',
                              '- [`tls`](../reference/configuration.md#tls).\n- Then set `planted_setting_name` as well.\n')])
passes(edits, pages)
case('crate-linked')
edits, pages = with_example([('A page the mutation suite plants', 'A page about `mycelium-commitment` the mutation suite plants')],
                            [('ids = ["concept:award", "crate:mycelium-commitment"]', 'ids = ["concept:award"]'),
                             ('example = "hello_mesh"\nids = []', 'example = "hello_mesh"\nids = ["crate:mycelium-commitment"]')])
passes(edits, pages)

# (a)
case('glob-workspace-member')
passes({'Cargo.toml': [('members = ["mycelium-core", ', 'members = ["mycelium-cor*", ')]})
case('descriptor-in-comment')
passes({'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\n/// Built by `mycelium::GuaranteeDescriptor::new`; a comment is not a registration:\n'
                                             '/// `GuaranteeDescriptor::new("stem.commented", 1)` and `GuaranteeDescriptor { .. }` and `GuaranteeDescriptor as Gd`.\n'
                                             '// impl Mk for GuaranteeDescriptor\nfn planted() {}\n')]})
case('unmapped-concept')
fails('concept:planted-term (concept) is not mapped',
      {'docs/guide/00-concepts.md': [('<a id="lane"></a>', '<a id="planted-term"></a>')]})
case('glossary-row-without-anchor')
fails('the glossary row "Planted term" has no <a id>',
      {'docs/guide/00-concepts.md': [('| <a id="seam"></a>', '| Planted term | native | a row | x |\n| <a id="seam"></a>')]})
case('glossary-row-tight')
fails('the glossary row "Planted tight" has no <a id>',
      {'docs/guide/00-concepts.md': [('| <a id="seam"></a>', '|Planted tight| native | a row | x |\n| <a id="seam"></a>')]})
case('glossary-row-indented')
fails('the glossary row "Planted indented" has no <a id>',
      {'docs/guide/00-concepts.md': [('| <a id="seam"></a>', ' | Planted indented | native | a row | x |\n| <a id="seam"></a>')]})
case('parser-guard-glossary')
fails('no "## Glossary quick-reference" table',
      {'docs/guide/00-concepts.md': [('\n## Glossary quick-reference\n', '\n## Glossary quick reference\n')]})
case('glossary-bold-row-short')
fails('the glossary row "**Mailbox**" has no <a id>',
      {'docs/guide/00-concepts.md': [('| <a id="seam"></a>', '| **Mailbox** | |\n| <a id="seam"></a>')]})
case('glossary-bold-row-with-text')
fails('the glossary row "**Mailbox**" has no <a id>',
      {'docs/guide/00-concepts.md': [('| <a id="seam"></a>', '| **Mailbox** | | durable, HLC-ordered delivery | |\n| <a id="seam"></a>')]})
case('glossary-bold-row-italic-no-link')
fails('the glossary row "**Mailbox**" has no <a id>',
      {'docs/guide/00-concepts.md': [('| <a id="seam"></a>', '| **Mailbox** | | *durable, HLC-ordered delivery* | |\n| <a id="seam"></a>')]})
case('unmapped-cargo-feature')
fails('cargo:mycelium-wasm-host/planted (cargo) is not mapped',
      {'mycelium-wasm-host/Cargo.toml': [('\nstem = [', '\nplanted = []\nstem = [')]})
case('implicit-cargo-feature')
fails('cargo:mycelium-commitment/planted-dep (cargo) is not mapped',
      {'mycelium-commitment/Cargo.toml': [('[dependencies]\n', '[dependencies]\nplanted-dep = { version = "1", optional = true }\n')]})
case('unmapped-crate')
fails('crate:mycelium-commitment (crate) is not mapped',
      {REG: [('ids = ["concept:award", "crate:mycelium-commitment"]', 'ids = ["concept:award"]')]})
case('unmapped-companion-guarantee')
fails('companion-guarantee:stem.planted_guarantee (companion-guarantee) is not mapped',
      # SR3: the stem registers no guarantee of its own any more (its two are core-declared), so one is planted.
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nfn planted() { let _ = mycelium::GuaranteeDescriptor::new("stem.planted_guarantee", 1); }\n')]})
case('non-literal-guarantee-id')
fails('takes an id that is not a string literal',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nfn planted() { let _ = GuaranteeDescriptor::new(PLANTED_ID, 1); }\n')]})
case('aliased-descriptor')
fails('imports GuaranteeDescriptor as Gd',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nuse mycelium::{GuaranteeDescriptor as Gd};\n')]})
case('type-alias-descriptor')
fails('a type alias for GuaranteeDescriptor',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\ntype Planted = mycelium::GuaranteeDescriptor;\n')]})
case('qualified-path-descriptor')
fails('a qualified path (<GuaranteeDescriptor>::…)',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nfn planted() { let _ = <mycelium::GuaranteeDescriptor>::new("stem.planted", 1); }\n')]})
case('descriptor-struct-literal')
fails('a GuaranteeDescriptor struct literal',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nfn planted(d: mycelium::GuaranteeDescriptor) -> mycelium::GuaranteeDescriptor '
                                                        '{ mycelium::GuaranteeDescriptor { revision: 2, ..d } }\n')]})
case('impl-for-descriptor')
fails('an impl block on GuaranteeDescriptor',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\ntrait Mk { fn mk() -> Self; }\nimpl Mk for mycelium::GuaranteeDescriptor '
                                                        '{ fn mk() -> Self { Self::new("stem.hidden_via_self", 1) } }\n')]})
case('descriptor-fn-item')
fails('GuaranteeDescriptor::new named without a call',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nfn planted() { let f = mycelium::GuaranteeDescriptor::new; let _ = f("stem.hidden_via_fnptr", 1); }\n')]})
case('inherent-impl-descriptor')
fails('an inherent impl on GuaranteeDescriptor',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nimpl mycelium::GuaranteeDescriptor { pub fn hidden() -> Self { Self::new("stem.hidden_inherent", 1) } }\n')]})
case('inherent-impl-lifetime')
fails('an inherent impl on GuaranteeDescriptor',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nimpl<\'a> mycelium::GuaranteeDescriptor { pub fn hidden_lt() -> Self { Self::new("stem.hidden_lifetime", 1) } }\n')]})
case('inherent-impl-where')
fails('an inherent impl on GuaranteeDescriptor',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nimpl mycelium::GuaranteeDescriptor where Self: Sized { pub fn hidden_where() -> Self { Self::new("stem.hidden_where", 1) } }\n')]})
case('char-literal-before-comment')
fails('companion-guarantee:stem.hidden_after_char (companion-guarantee) is not mapped',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\nconst Q: char = \'"\'; const OPEN: &str = "x/*y";\n'
                                             'fn planted() -> mycelium::GuaranteeDescriptor { mycelium::GuaranteeDescriptor::new("stem.hidden_after_char", 1) }\n'
                                             'const CLOSE: &str = "*/";\n')]})
case('early-test-module')
fails('companion-guarantee:stem.planted_after_a_test_module (companion-guarantee) is not mapped',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\n#[cfg(test)]\nmod early_helpers {}\n\n'
                                                        'fn planted() { let _ = mycelium::GuaranteeDescriptor::new("stem.planted_after_a_test_module", 1); }\n')]})
case('brace-in-string')
fails('companion-guarantee:stem.planted_after_a_brace (companion-guarantee) is not mapped',
      {'mycelium-wasm-host/src/rules.rs': [('\n];\n', '\n];\n\n#[cfg(test)]\nmod brace_helpers { const OPEN: &str = "{"; const C: char = \'{\'; }\n\n'
                                                        'fn planted() { let _ = GuaranteeDescriptor::new("stem.planted_after_a_brace", 1); }\n')]})
case('unit-key-without-heading')
fails('the unit-file key `[[planted]]` (src/capability_config.rs) has no section heading',
      {'src/capability_config.rs': [('    #[serde(default, rename = "serve")]\n',
                                     '    #[serde(default, rename = "planted")]\n    pub planteds: Vec<ServeDecl>,\n    #[serde(default, rename = "serve")]\n')]})
case('restricted-unit-field')
fails('the unit-file key `[[budget]]` (src/capability_config.rs) has no section heading',
      {'src/capability_config.rs': [('    #[serde(default, rename = "serve")]\n',
                                     '    #[serde(default, rename = "budget")]\n    pub(crate) budgets: Vec<ServeDecl>,\n    #[serde(default, rename = "serve")]\n')]})
case('private-unit-field')
fails('the unit-file key `planted_limit` (src/capability_config.rs) has no section heading',
      {'src/capability_config.rs': [('    #[serde(default, rename = "serve")]\n',
                                     '    #[serde(default)]\n    planted_limit: Option<u64>,\n    #[serde(default, rename = "serve")]\n')]})
case('parser-guard-unit-code')
fails('no `pub struct NodeCapabilityConfig` with fields',
      {'src/capability_config.rs': [('pub struct NodeCapabilityConfig {', 'pub struct NodeCapabilityConfigV2 {')]})
case('unit-heading-without-key')
fails('the section `[[planted]]` names no key of NodeCapabilityConfig',
      {'docs/reference/unit-file.md': [('\n## `[[serve]]`\n', '\n## `[[planted]]`\n\n## `[[serve]]`\n')]})
case('unit-subtable-gone')
fails('the unit-file table [activation.confine.egress] is not in the code',
      {'src/capability_config.rs': [('    pub egress: Option<EgressDecl>,', '    pub egresses: Option<EgressDecl>,')]})
case('stale-registry-id')
fails('rule:prov.shed is mapped but no source has it',
      {'docs/reference/rule-catalogue.json': [('"id": "prov.shed"', '"id": "prov.shedding"')]})
case('stale-link')
fails('links rule:prov.planted, which no source has',
      {REG: [('links = ["rule:ae.preflight"', 'links = ["rule:prov.planted", "rule:ae.preflight"')]})
case('mapped-twice')
fails('concept:mandate is mapped twice',
      {REG: [('ids = ["concept:evidence-journal"]', 'ids = ["concept:evidence-journal", "concept:mandate"]')]})
case('exclusion-without-reason')
fails('an exclusion has no reason', {REG: [('reason = "An external prerequisite', 'reason = ""\nids_ = 1\nwhy = "An external prerequisite')]})
case('unknown-registry-key')
fails('has an unknown key `link`',
      {REG: [('links = ["rule:ae.preflight"', 'link = ["rule:ae.preflight"')]})
case('unknown-top-level-key')
fails('unknown top-level key `planted`', {REG: [('# The feature registry', 'planted = 1\n# The feature registry')]})
case('list-key-not-a-list')
fails('feature "Published node": `links` must be a list of strings',
      {REG: [('name = "Published node"\npage = "published-node.md"\n', 'name = "Published node"\npage = "published-node.md"\nlinks = "concept:planted"\n')]})
case('plans-not-a-list')
fails('`plans` must be a list of strings', {REG: [('plans = ["docs/plans/adopter-surface.md X2"]', 'plans = "docs/plans/adopter-surface.md X2"')]})
case('plan-absent')
fails('which is no plan', {REG: [('plans = ["docs/plans/adopter-surface.md X2"]', 'plans = ["docs/plans/planted.md"]')]})
case('plan-anchor-absent')
fails('docs/plans/adopter-surface.md has no anchor `planted`', {REG: [('plans = ["docs/plans/adopter-surface.md X2"]', 'plans = ["docs/plans/adopter-surface.md#planted"]')]})
case('plan-row-absent')
fails('docs/plans/adopter-surface.md has no row `X99`', {REG: [('plans = ["docs/plans/adopter-surface.md X2"]', 'plans = ["docs/plans/adopter-surface.md X99"]')]})
case('name-not-a-string')
fails('`name` must be a string',
      {REG: [('name = "Published node"\n', 'name = 1\n')]})
case('watch-not-a-list')
fails('feature "Published node": `example_watch` must be a list of strings',
      {REG: [('example_watch = ["published_node", "release_artefact"]', 'example_watch = "published_node"')]})
case('id-not-a-string')
fails('feature "Published node": `ids` must be a list of strings',
      {REG: [('ids = ["concept:published-node"]', 'ids = ["concept:published-node", 1]')]})
case('reason-not-a-string')
fails('`reason` must be a string', {REG: [('reason = "An external prerequisite', 'reason = 1\nwhy = "An external prerequisite')]})
case('todo-page')
fails('feature "Published node" is "todo": a feature lands with its page',
      {REG: [('page = "published-node.md"\n', 'page = "todo"\n')]})
case('todo-page-with-planned')  # naming the page it will have does not admit a "todo" either
fails('feature "Published node" is "todo": a feature lands with its page',
      {REG: [('page = "published-node.md"\n', 'page = "todo"\nplanned = "published-node.md"\n')]})
case('planned-key')
fails('feature "Published node" has an unknown key `planned`',
      {REG: [('page = "published-node.md"\n', 'page = "published-node.md"\nplanned = "published-node.md"\n')]})
case('feature-without-page')
fails('feature "Published node" names no page',
      {REG: [('name = "Published node"\npage = "published-node.md"\n', 'name = "Published node"\n')]})

# (b)
case('page-not-in-registry')
fails('docs/features/planted-orphan.md is not in the registry', pages={'planted-orphan.md': EXAMPLE_PAGE})
case('registry-page-missing')
fails('page inference-routed.md does not exist', {REG: [('page = "inference-routing.md"', 'page = "inference-routed.md"')]})
case('two-features-one-page')
fails('the page inference-routing.md is named by two features',
      {REG: [('# The feature registry', '[[feature]]\nname = "Planted twin"\npage = "inference-routing.md"\nexample = "none"\nids = []\n\n# The feature registry')]})
case('subdirectory')
fails('docs/features/planted/ is a subdirectory', dirs=['planted'])

# (c)
case('missing-section')
fails("missing: ['See it work']", {FLEET: [('\n## See it work\n', '\n## Seeing it work\n')]})
case('sections-out-of-order')
fails('expected the six, in order', {FLEET: [('\n## Turn it on\n', '\n## @@\n'), ('\n## See it work\n', '\n## Turn it on\n'),
                                             ('\n## @@\n', '\n## See it work\n')]})

# (d)
case('dead-anchor')
fails('names an anchor', {FLEET: [('20-authorising-actions.md#checking-your-evaluator-against-the-contract',
                                   '20-authorising-actions.md#checking-your-evaluator')]})
case('dead-glossary-anchor')
fails('names an anchor docs/guide/00-concepts.md does not have',
      {FLEET: [('00-concepts.md#history-scope', '00-concepts.md#history-scopes')]})
case('dead-link')
fails('does not resolve', {FLEET: [('(../../src/agent/fleet_history.rs)', '(../../src/agent/fleet_histories.rs)')]})
case('reference-style-link')
fails('a reference-style link', {FLEET: [('\n## Go deeper\n', '\nSee also [the glossary][g].\n\n[g]: ../guide/00-concepts.md#nowhere\n\n## Go deeper\n')]})
case('titled-link')
fails('a titled link', {FLEET: [('\n## Go deeper\n', '\nSee also [the glossary](../guide/00-concepts.md#nowhere "glossary").\n\n## Go deeper\n')]})
case('a-href')
fails('an <a href>', {FLEET: [('\n## Go deeper\n', '\nSee also <a href="../guide/00-concepts.md#nowhere">the glossary</a>.\n\n## Go deeper\n')]})

# (e)
case('absent-fn')
fails('no fn, struct, enum, trait, const, type or static at_least', {FLEET: [('[`Rule::at_most`]', '[`Rule::at_least`]')]})
case('library-file-by-its-name')
fails('static action_evaluator is in', {FLEET: [('\n## Go deeper\n', '\nSee also [`action_evaluator`](../../src/agent/action_evaluator.rs).\n\n## Go deeper\n')]})
case('example-by-its-name')
passes({FLEET: [('\n## Go deeper\n', '\nSee also [`federation_node`](../../examples/federation_node.rs).\n\n## Go deeper\n')]})
case('absent-qualifier')
fails('no struct, enum, trait or type NoSuchRule', {FLEET: [('[`Rule::scoped`]', '[`NoSuchRule::scoped`]')]})
case('dead-code-item-link')
fails('does not resolve', {FLEET: [('[`Rule::at_most`](../../src/agent/action_evaluator.rs)',
                                     '[`Rule::at_most`](../../src/agent/action_evaluators.rs)')]})
case('in-code-without-item')
edits, pages = with_example([('## Turn it on\n\n', '## Turn it on\n\nThis feature is turned on in code.\n\n')])
fails('says "This feature is turned on in code" but links no code item', edits, pages)

# (f)
case('missing-config-row')
fails('names the configuration field `control_min_peers_seen`, which has no row',
      {FLEET: [('[`control_min_peers_heard`]', '[`control_min_peers_seen`]')]})
case('parser-guard-fields')
fails('no field rows found under "## The fields"', {'docs/reference/configuration.md': [('\n## The fields\n', '\n## Fields\n')]})

# P4
case('config-link-to-another-field')
fails('links the configuration field `max_clock_drift_ms` to #tls',
      {FLEET: [('(../reference/configuration.md#max_clock_drift_ms)', '(../reference/configuration.md#tls)')]})
case('config-link-to-the-table')
fails('links the configuration field `max_clock_drift_ms` to #the-fields',
      {FLEET: [('(../reference/configuration.md#max_clock_drift_ms)', '(../reference/configuration.md#the-fields)')]})
case('guarantee-link-to-another-entry')
fails('links the guarantee `ae.authorised_at_seam` to #gw.tls',
      {ROUTING: [('[`ae.authorised_at_seam`](../reference/guarantee-catalogue.md#ae.authorised_at_seam)',
                  '[`ae.authorised_at_seam`](../reference/guarantee-catalogue.md#gw.tls)')]})
case('rule-link-to-another-entry')
fails('links the rule `ae.preflight` to #gatewayauth',
      {ROUTING: [('(../reference/rule-catalogue.md#aepreflight)', '(../reference/rule-catalogue.md#gatewayauth)')]})
case('catalogue-link-naming-two-ids')
fails('one link to the guarantee catalogue names 2 ids',
      {ROUTING: [('[`ae.authorised_at_seam`](../reference/guarantee-catalogue.md#ae.authorised_at_seam) and [`ae.recorded_before_dispatch`](../reference/guarantee-catalogue.md#ae.recorded_before_dispatch)',
                  '[`ae.authorised_at_seam` and `ae.recorded_before_dispatch`](../reference/guarantee-catalogue.md#ae.authorised_at_seam)')]})
case('config-row-without-anchor')
fails('the field row `bind_address` carries no', {'docs/reference/configuration.md': [('<a id="bind_address"></a>', '')]})
case('ledger-row-without-anchor')
fails('a ledger row carries no <a id>', {'docs/operations/what-is-proven.md': [('<a id="hot-path-cost"></a>', '')]})
case('ledger-anchor-twice')
fails('the anchor `hot-path-cost` is also line', {'docs/operations/what-is-proven.md': [('<a id="gateway-overhead"></a>', '<a id="hot-path-cost"></a>')]})

# (g)
case('absent-test')
fails('no fn the_tally_scope_converges_and_never_refuses is in a file',
      {FLEET: [('`the_tally_scope_converges_and_refuses_after_convergence`', '`the_tally_scope_converges_and_never_refuses`')]})
case('absent-test-in-first-paragraph')
fails('no fn planted_absent_test is in a file',
      {FLEET: [('\n## See it work\n\n', '\n## See it work\n\n`planted_absent_test`, in [its file](../../src/agent/fleet_history_tests.rs).\n\n')]})
case('short-test-absent')
fails('no fn tally_converges is in a file', {FLEET: [('`the_tally_scope_converges_and_refuses_after_convergence`', '`tally_converges`')]})
case('none-names-no-test')
fails('names no test that runs the feature end to end',
      {ROUTING: [('`a_confidential_request_is_routed_to_an_in_domain_model_and_the_external_one_is_passed_over`', 'one test')]})
case('test-without-file')
fails('read as a test, but its paragraph links no .rs file',
      {ROUTING: [('\n## What it guarantees', '\n`planted_test_name` runs it too.\n\n## What it guarantees')]})
case('not-a-test')
fails('has no #[test] attribute',
      {'src/agent/fleet_history_tests.rs': [('#[tokio::test(flavor = "multi_thread", worker_threads = 8)]\nasync fn the_tally_scope',
                                             '// #[tokio::test] commented out\nasync fn the_tally_scope')]})
case('excepted-test')
fails('which scripts/test-coverage-exceptions.txt excepts',
      {'scripts/test-coverage-exceptions.txt': [('\n# Measurements and tools', '\nrust src/lib.rs::mycelium::agent::fleet_history::tests::the_tally_scope_converges_and_refuses_after_convergence — planted\n\n# Measurements and tools')]})
case('in-code-without-test')
fails('names no test that runs that code', {ROUTING: [('- `guide_20_routing_policy`, in', '- The test guide_20_routing_policy, in')]})

# (j) the adapter contract: a row per adapter, a test per carried cell, in the file it links, in the vocabulary.
CONTRACT = module.ADAPTER_PAGE
case('adapter-row-missing')
fails('no row for adapter `MCP door`', {CONTRACT: [('| **MCP door** |', '| **MCP-door** |')]})
case('adapter-carried-without-test')
fails('a carried cell must name its test and link its file', {CONTRACT: [('carried — `a_receipt_names_its_rung_and_nothing_above_it`', 'carried — the receipt')]})
case('adapter-test-not-in-file')
fails('names the test `a_receipt_names_its_rung_and_nothing_below_it`, which is not in', {CONTRACT: [('`a_receipt_names_its_rung_and_nothing_above_it`', '`a_receipt_names_its_rung_and_nothing_below_it`')]})
case('adapter-cell-vocabulary')
fails('a cell reads carried, not carried or not applicable', {CONTRACT: [('| not applicable — a tool call keeps no session |', '| n/a — a tool call keeps no session |')]})

named = module.named_test_list(ROOT)
assert len(named) >= 5, named
adapter_named = [n for n in named if n[0] == CONTRACT]
assert adapter_named, 'the contract page contributes no tests to the executed mode'
assert any(f[0].endswith('.py') for _, _, f in adapter_named) and any(f[0].endswith('.ts') for _, _, f in adapter_named), adapter_named


def log_for(entries):
    """A CI log for (test, repository file, right target?) entries: libtest's form for a Rust file, pytest's `-v`
    line for a Python file, jest's `--verbose` block for a TypeScript file."""
    lines = []
    for test, file, right in entries:
        if file.endswith('.py'):
            # pytest's real form: the nodeid under the *first* package's rootdir of a multi-package run, which is why
            # `check_executed` must canonicalise against the tracked files (#676's review, findings 1 and 4) — a
            # repository-relative path here would pass a gate the real logs fail.
            mangled = f'langgraph-checkpoint-mycelium/{Path(file).name}'
            lines.append(f'{mangled if right else "other/" + Path(file).name}::{test}[p0] PASSED')
            continue
        if file.endswith('.ts'):
            short = file.split('/', 1)[1] if right else 'other.test.ts'
            lines.append(f'PASS {short}')
            lines.append(f'  ✓ {test} (3 ms)')
            continue
        crate, within = module.crate_of(ROOT, file)
        binary_target = module.bin_of(ROOT, file)
        if binary_target is not None:  # a `src/bin/` test runs under its binary's own target, as the Test job logs it
            target, binary = binary_target if right else ('src/lib.rs', crate)
            lines.append(f'\x1b[1m\x1b[92m     Running\x1b[0m unittests {target} (target/debug/deps/{binary}-9fc7d549f7049e34)')
        elif within.startswith('tests/'):
            stem = Path(within).stem
            binary = stem if right else 'some_other_binary'
            lines.append(f'     Running {within} (target/debug/deps/{binary}-0123abcd)')
        else:
            binary = crate if right else 'some_other_crate'
            lines.append(f'     Running unittests src/lib.rs (target/debug/deps/{binary}-0123abcd)')
        lines.append(f'test some::module::{test} ... ok')
    return '\n'.join(lines) + '\n'


with tempfile.TemporaryDirectory() as logs:
    log = Path(logs) / '1.log'
    # One test may be named by two pages (a feature page and the adapter contract both cite the same `fn`), so a
    # planted log omits or misplaces *every* entry of the chosen test, not the entry at one index.
    same = lambda a, b: (a[1], a[2]) == (b[1], b[2])
    case('test-not-executed')
    log.write_text(log_for([(t, files[0], True) for n in named if not same(n, named[0]) for _, t, files in [n]]))
    errors = module.check_executed(ROOT, logs)
    assert any(f'`{named[0][1]}`' in e and 'which no job of this run executed' in e for e in errors), errors
    case('script-key-not-a-run')
    crate, within = module.crate_of(ROOT, named[0][2][0])
    log.write_text(log_for([(t, files[0], True) for n in named if not same(n, named[0]) for _, t, files in [n]])
                   + f'@@case@@ {within}::{crate}::{named[0][1]}\n')
    errors = module.check_executed(ROOT, logs)
    assert any(f'`{named[0][1]}`' in e and 'which no job of this run executed' in e for e in errors), errors
    case('test-in-wrong-target')
    log.write_text(log_for([(t, files[0], not same(n, named[0])) for n in named for _, t, files in [n]]))
    errors = module.check_executed(ROOT, logs)
    assert any(f'`{named[0][1]}`' in e for e in errors), errors
    case('integration-test-in-wrong-binary')
    integration = [n for n in named if module.crate_of(ROOT, n[2][0])[1].startswith('tests/')]
    assert integration, named
    log.write_text(log_for([(t, files[0], not same(n, integration[0])) for n in named for _, t, files in [n]]))
    errors = module.check_executed(ROOT, logs)
    assert any(f'`{integration[0][1]}`' in e for e in errors), errors
    # A test in a binary target, in the real log's form (run 42433278380's Test job): the gate once required every
    # `src/` test to run under the crate's name, so `parse_minimal` — executed under `skillrunner` — read as never run.
    case('bin-test-executed')
    snippet = ('2026-11-08T01:39:21.4094408Z \x1b[1m\x1b[92m     Running\x1b[0m unittests src/bin/skillrunner/main.rs '
               '(target/debug/deps/skillrunner-9fc7d549f7049e34)\n'
               '2026-11-08T01:39:21.4128470Z test config::tests::parse_minimal ... ok\n')
    others = [(t, files[0], True) for _, t, files in named if t != 'parse_minimal']
    log.write_text(log_for(others) + snippet)
    assert module.check_executed(ROOT, logs) == [], module.check_executed(ROOT, logs)
    case('bin-test-in-library-target')
    log.write_text(log_for(others) + snippet.replace('unittests src/bin/skillrunner/main.rs', 'unittests src/lib.rs')
                   .replace('deps/skillrunner-', 'deps/mycelium-'))
    errors = module.check_executed(ROOT, logs)
    assert any('`parse_minimal`' in e for e in errors), errors
    case('executed-baseline')
    log.write_text(log_for([(t, files[0], True) for _, t, files in named]))
    assert module.check_executed(ROOT, logs) == [], module.check_executed(ROOT, logs)
    # (j), the CI half: a carried cell whose test no job executed — the Python one, the TypeScript one, a Rust one —
    # fails; every one executed in its own file passes.
    case('adapter-test-not-executed')
    for drop in [next(n for n in adapter_named if n[2][0].endswith('.py')), next(n for n in adapter_named if n[2][0].endswith('.ts')),
                 next(n for n in adapter_named if n[2][0].endswith('.rs'))]:
        log.write_text(log_for([(t, files[0], True) for n in named if not same(n, drop) for _, t, files in [n]]))
        errors = module.check_executed(ROOT, logs)
        assert any(f'`{drop[1]}`' in e and 'which no job of this run executed' in e for e in errors), (drop, errors)
    case('adapter-executed-baseline')
    log.write_text(log_for([(t, files[0], True) for _, t, files in named]))
    assert module.check_executed(ROOT, logs) == [], module.check_executed(ROOT, logs)

# (h)
case('example-for-none-feature')
fails('has a row `fleet_history_limits` for "Fleet-wide history limits"',
      {'examples/README.md': [('\n| [`hello_mesh`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](hello_mesh.rs) | ●',
                               '\n| [`fleet_history_limits`](../docs/features/fleet-history-limits.md) · [src](hello_mesh.rs) | ● | · | · | · | Intro | CLI | · | · | · | · | · |\n| [`hello_mesh`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](hello_mesh.rs) | ●')]})
case('example-row-tight')
fails('has a row `fleet_history_limits` for "Fleet-wide history limits"',
      {'examples/README.md': [('\n| [`hello_mesh`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](hello_mesh.rs) | ●',
                               '\n|[`fleet_history_limits`](../docs/features/fleet-history-limits.md) · [src](hello_mesh.rs) | ● | · | · | · | Intro | CLI | · | · | · | · | · |\n| [`hello_mesh`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](hello_mesh.rs) | ●')]})
case('example-absent-from-index')
fails('records the example `routing_demo`, which is not a row',
      {REG: [('page = "inference-routing.md"\nexample = "none"', 'page = "inference-routing.md"\nexample = "routing_demo"')]})
case('example-missing')
fails('has a page but records no example', {REG: [('page = "inference-routing.md"\nexample = "none"\n', 'page = "inference-routing.md"\n')]})
case('example-row-without-status')
edits, pages = with_example(other={'examples/README.md': [
    ('[`hello_mesh`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](hello_mesh.rs) | ● | · | · | · | Intro | CLI | · | · | · | · | · |',
     '[`hello_mesh`](../docs/develop/sharing-state.md#examples-that-show-this) · [src](hello_mesh.rs) | ● | · | · | · | Intro | CLI | · | · | · | ? | · |')]})
fails('the row `hello_mesh` has no CI status', edits, pages)
case('see-without-index-link')
edits, pages = with_example([('[`hello_mesh`](../../examples/README.md#the-capability-matrix) in the example index.', '`hello_mesh` runs it.')])
fails('See it work does not link the example index', edits, pages)
case('none-without-sentence')
fails('does not open with "No runnable example exists"', {ROUTING: [('No runnable example exists', 'There is no example')]})
case('parser-guard-matrix')
fails('no capability matrix rows found', {'examples/README.md': [('\n## The capability matrix\n', '\n## The matrix\n')]})

# (i)
case('concept-not-linked')
fails('does not link concept:history-scope', {FLEET: [('[history scope](../guide/00-concepts.md#history-scope)', 'history scope')]})
case('crate-not-linked')
edits, pages = with_example(reg_edits=[('ids = ["concept:award", "crate:mycelium-commitment"]', 'ids = ["concept:award"]'),
                                       ('example = "hello_mesh"\nids = []', 'example = "hello_mesh"\nids = ["crate:mycelium-commitment"]')])
fails('does not link crate:mycelium-commitment', edits, pages)
case('guarantee-not-linked')
fails('does not link guarantee:ae.authorised_at_seam',
      {ROUTING: [('[`ae.authorised_at_seam`](../reference/guarantee-catalogue.md#ae.authorised_at_seam) and ', '')]})

case('page-not-on-map')
fails('no row lists the page skills.md', {'docs/capabilities.md': [('[skills](features/skills.md), ', '')]})
case('page-not-on-front-page')
fails('"The pages" has no row for skills.md', {'docs/features/README.md': [('| [Skills](skills.md) |', '| Skills |')]})
case('map-link-in-another-column')  # a substring check passed this: the link is in the row, not where it lists pages
fails('no row lists the page skills.md in its mechanisms column',
      {'docs/capabilities.md': [('[skills](features/skills.md), ', ''),
                                ('| [Chat](../examples/chat/README.md)', '| [skills](features/skills.md), [Chat](../examples/chat/README.md)')]})
case('front-page-link-in-another-row')  # likewise: another row's description links the page
fails('"The pages" has no row for skills.md',
      {'docs/features/README.md': [('| [Skills](skills.md) |', '| Skills |'),
                                   ('| [LLM prompt skills](llm-prompt-skills.md) | A model-backed',
                                    '| [LLM prompt skills](llm-prompt-skills.md) | Beside [skills](skills.md), a model-backed')]})
case('parser-guard-front-page')
fails('no "## The pages" section', {'docs/features/README.md': [('\n## The pages\n', '\n## Pages\n')]})

settle()
POSITIVE = {'baseline', 'example-by-its-name', 'example-baseline', 'executed-baseline', 'bin-test-executed', 'fenced-unit-heading', 'fenced-page-heading',
            'glob-workspace-member', 'descriptor-in-comment',
            'external-link', 'descriptor-in-test-file', 'nested-test-module', 'turn-on-name-without-file',
            'crate-linked'}
print(f'test-check-feature-pages: {len(CASES) - len(POSITIVE)} negative mutations rejected; '
      f'{len(POSITIVE)} positive baselines passed')
